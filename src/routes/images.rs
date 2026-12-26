use std::io::Cursor;

use axum::{
    extract::{
        multipart::Multipart,
        rejection::JsonRejection,
        DefaultBodyLimit, Json, State,
    },
    http::header,
    response::{IntoResponse, Response},
    routing::post,
    Router,
};
use image::{
    codecs::gif::{GifDecoder, GifEncoder},
    imageops::{self, FilterType},
    AnimationDecoder, DynamicImage, Frame, ImageFormat, Rgba, RgbaImage,
};
use serde::Deserialize;

use crate::{error::ApiError, state::AppState, text::TextFont};

const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_PIXELS: u64 = 4096 * 4096;
const MAX_TEXT_CHARS: usize = 2000;
const DEFAULT_FONT: &str = "M PLUS Rounded 1c (mplus).ttf";
const CAPTION_FONT: &str = "futura.otf";

const FONTS: &[(&str, &[u8])] = &[
    (
        "Dancing Script (script).ttf",
        include_bytes!("../../assets/fonts/Dancing Script (script).ttf"),
    ),
    (
        "Dela Gothic One (dela).ttf",
        include_bytes!("../../assets/fonts/Dela Gothic One (dela).ttf"),
    ),
    (
        "DotGhotic16 (dot).ttf",
        include_bytes!("../../assets/fonts/DotGhotic16 (dot).ttf"),
    ),
    (
        "Exo 2 (exo2).ttf",
        include_bytes!("../../assets/fonts/Exo 2 (exo2).ttf"),
    ),
    (
        "Generic.otf",
        include_bytes!("../../assets/fonts/Generic.otf"),
    ),
    (
        "M PLUS Rounded 1c (mplus).ttf",
        include_bytes!("../../assets/fonts/M PLUS Rounded 1c (mplus).ttf"),
    ),
    (
        "NivaBook.ttf",
        include_bytes!("../../assets/fonts/NivaBook.ttf"),
    ),
    (
        "Open Sans (opensans).ttf",
        include_bytes!("../../assets/fonts/Open Sans (opensans).ttf"),
    ),
    (
        "Poltawski Nowy (poltawski).ttf",
        include_bytes!("../../assets/fonts/Poltawski Nowy (poltawski).ttf"),
    ),
    (
        "Reggae One (reggae).ttf",
        include_bytes!("../../assets/fonts/Reggae One (reggae).ttf"),
    ),
    (
        "RocknRoll One (rocknroll).ttf",
        include_bytes!("../../assets/fonts/RocknRoll One (rocknroll).ttf"),
    ),
    (
        "Vina Sans (vina).ttf",
        include_bytes!("../../assets/fonts/Vina Sans (vina).ttf"),
    ),
    (
        "futura.otf",
        include_bytes!("../../assets/fonts/futura.otf"),
    ),
    (
        "gg sans medium.ttf",
        include_bytes!("../../assets/fonts/gg sans medium.ttf"),
    ),
    (
        "gg sans semibold.ttf",
        include_bytes!("../../assets/fonts/gg sans semibold.ttf"),
    ),
    (
        "gg sans.ttf",
        include_bytes!("../../assets/fonts/gg sans.ttf"),
    ),
    (
        "novus bold.otf",
        include_bytes!("../../assets/fonts/novus bold.otf"),
    ),
    (
        "novus light.otf",
        include_bytes!("../../assets/fonts/novus light.otf"),
    ),
    (
        "novus regular.otf",
        include_bytes!("../../assets/fonts/novus regular.otf"),
    ),
];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/quote", post(quote))
        .route("/caption", post(caption))
        .layer(DefaultBodyLimit::max(MAX_IMAGE_BYTES))
}

#[derive(Deserialize)]
struct QuoteRequest {
    avatar_url: String,
    content: String,
    display_name: String,
    username: String,
    #[serde(default)]
    font: Option<String>,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    contrast: bool,
    #[serde(default)]
    flip: bool,
    #[serde(default, rename = "new")]
    new_layout: bool,
    #[serde(default)]
    blur: bool,
    #[serde(default)]
    brightness: bool,
    #[serde(default)]
    pixelate: bool,
    #[serde(default)]
    solarize: bool,
    #[serde(default)]
    gif: bool,
}

async fn quote(
    State(state): State<AppState>,
    payload: Result<Json<QuoteRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(payload) = payload.map_err(|rejection| ApiError::bad_request(rejection.body_text()))?;
    validate_text(&payload.content, "content")?;
    validate_text(&payload.display_name, "display_name")?;
    validate_text(&payload.username, "username")?;

    let avatar_url = payload.avatar_url.trim();
    validate_http_url(avatar_url)?;

    let font_name = payload.font.unwrap_or_else(|| DEFAULT_FONT.to_string());
    let font = load_font(&font_name)?;
    let color_white = match payload.color.as_deref().unwrap_or("black") {
        "white" => true,
        "black" => false,
        _ => return Err(ApiError::bad_request("color must be black or white")),
    };
    let avatar_bytes = download_image(&state, avatar_url).await?;
    let avatar = decode_static(&avatar_bytes)?;
    let _ = payload.gif;

    let rendered = render_quote(QuoteOptions {
        avatar,
        content: payload.content,
        display_name: payload.display_name,
        username: payload.username,
        font,
        color_white,
        contrast: payload.contrast,
        flip: payload.flip,
        new_layout: payload.new_layout,
        blur: payload.blur,
        brightness: payload.brightness,
        pixelate: payload.pixelate,
        solarize: payload.solarize,
    });

    Ok(image_response("image/png", encode_png(rendered)?))
}

async fn caption(mut multipart: Multipart) -> Result<Response, ApiError> {
    let mut image_bytes: Option<Vec<u8>> = None;
    let mut caption = String::new();
    let mut to_gif = false;

    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(error) => {
                return Err(ApiError::bad_request(format!(
                    "invalid multipart form: {error}"
                )))
            }
        };
        let name = field.name().unwrap_or_default().to_string();

        match name.as_str() {
            "image" => {
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|error| ApiError::bad_request(format!("invalid image field: {error}")))?;
                image_bytes = Some(bytes.to_vec());
            }
            "caption" => {
                caption = field
                    .text()
                    .await
                    .map_err(|error| ApiError::bad_request(format!("invalid caption field: {error}")))?;
            }
            "togif" => {
                let value = field
                    .text()
                    .await
                    .map_err(|error| ApiError::bad_request(error.to_string()))?;
                to_gif = value.trim().eq_ignore_ascii_case("true");
            }
            _ => {}
        }
    }

    let Some(image_bytes) = image_bytes else {
        return Err(ApiError::bad_request("missing image"));
    };
    validate_text(&caption, "caption")?;

    let font = load_font(CAPTION_FONT)?;
    let format =
        image::guess_format(&image_bytes).map_err(|_| ApiError::bad_request("invalid image"))?;

    if format == ImageFormat::Gif {
        let gif = render_gif(&image_bytes, &caption, &font)?;
        return Ok(image_response("image/gif", gif));
    }

    let frame = image::load_from_memory_with_format(&image_bytes, format)
        .map_err(|_| ApiError::bad_request("invalid image"))?
        .to_rgba8();
    check_dimensions(frame.width(), frame.height())?;
    let processed = caption_frame(&frame, &caption, &font);
    let _ = to_gif;

    Ok(image_response("image/png", encode_png(processed)?))
}

fn image_response(content_type: &'static str, body: Vec<u8>) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

fn internal(message: impl Into<String>) -> ApiError {
    ApiError::internal(message)
}

fn validate_text(value: &str, name: &str) -> Result<(), ApiError> {
    if value.chars().count() > MAX_TEXT_CHARS {
        return Err(ApiError::bad_request(format!(
            "{name} is too long (max {MAX_TEXT_CHARS} characters)"
        )));
    }

    Ok(())
}

fn validate_http_url(url: &str) -> Result<(), ApiError> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| ApiError::bad_request("avatar_url must be an http(s) URL"))?;

    if rest.is_empty() || rest.starts_with('/') || rest.contains(char::is_whitespace) {
        return Err(ApiError::bad_request("invalid avatar_url"));
    }

    Ok(())
}

fn check_dimensions(width: u32, height: u32) -> Result<(), ApiError> {
    if width == 0 || height == 0 || width as u64 * height as u64 > MAX_PIXELS {
        return Err(ApiError::bad_request("image dimensions are not supported"));
    }

    Ok(())
}

fn font_bytes(name: &str) -> Option<&'static [u8]> {
    FONTS
        .iter()
        .find(|(font_name, _)| *font_name == name)
        .map(|(_, bytes)| *bytes)
}

fn load_font(name: &str) -> Result<TextFont, ApiError> {
    let name = name.trim();
    let bytes = font_bytes(name).ok_or_else(|| ApiError::bad_request(format!("unknown font: {name}")))?;
    TextFont::from_bytes(bytes).map_err(|error| internal(format!("could not load font: {error}")))
}

async fn download_image(state: &AppState, url: &str) -> Result<Vec<u8>, ApiError> {
    let response = state.client.get(url).send().await?;
    let status = response.status();

    if !status.is_success() {
        return Err(crate::util::status_error("image", status));
    }

    let bytes = response.bytes().await?;

    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(ApiError::bad_request("image is too large"));
    }

    Ok(bytes.to_vec())
}

fn decode_static(bytes: &[u8]) -> Result<RgbaImage, ApiError> {
    let image =
        image::load_from_memory(bytes).map_err(|_| ApiError::bad_request("invalid image"))?;
    check_dimensions(image.width(), image.height())?;
    Ok(image.to_rgba8())
}

fn encode_png(image: RgbaImage) -> Result<Vec<u8>, ApiError> {
    let mut bytes = Vec::new();
    DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .map_err(|error| internal(format!("failed to encode PNG: {error}")))?;
    Ok(bytes)
}

struct QuoteOptions {
    avatar: RgbaImage,
    content: String,
    display_name: String,
    username: String,
    font: TextFont,
    color_white: bool,
    contrast: bool,
    flip: bool,
    new_layout: bool,
    blur: bool,
    brightness: bool,
    pixelate: bool,
    solarize: bool,
}

fn render_quote(options: QuoteOptions) -> RgbaImage {
    let transparency = if options.new_layout {
        315
    } else if options.color_white {
        255
    } else {
        280
    };
    let mut background = gradient_overlay(
        &options.avatar,
        options.color_white,
        transparency,
        options.flip,
        options.new_layout,
    );

    if options.contrast {
        background = grayscale(&background);
    }
    if options.blur {
        background = imageops::blur(&background, 10.0);
    }
    if options.brightness {
        brighten(&mut background, 1.5);
    }
    if options.pixelate {
        background = pixelate(&background);
    }
    if options.solarize {
        solarize(&mut background);
    }

    let (canvas_width, canvas_height) = if options.new_layout {
        (592_u32, 743_u32)
    } else {
        (857_u32, 450_u32)
    };
    let box_color = if options.color_white {
        Rgba([255, 255, 255, 255])
    } else {
        Rgba([0, 0, 0, 255])
    };
    let fill_color = if options.color_white {
        Rgba([0, 0, 0, 255])
    } else {
        Rgba([255, 255, 255, 255])
    };
    let muted_color = Rgba([89, 89, 89, 255]);
    let mut canvas = RgbaImage::from_pixel(canvas_width, canvas_height, box_color);
    let (paste_width, paste_height) = if options.new_layout {
        (592_u32, 743_u32)
    } else {
        (450_u32, 450_u32)
    };
    let resized = imageops::resize(&background, paste_width, paste_height, FilterType::Lanczos3);
    let paste_x = if options.flip && !options.new_layout {
        (857.0 / 2.0 - 20.0).round() as i64
    } else {
        0
    };
    imageops::overlay(&mut canvas, &resized, paste_x, 0);

    let width = canvas_width as f32;
    let height = canvas_height as f32;
    let x = if options.flip {
        width / 2.0 - 210.0 - 15.0
    } else if options.new_layout {
        width / 2.0 + 25.0
    } else {
        width / 2.0 + 210.0
    };
    let y = height / 2.0;

    let wrapped = wrap_columns(&options.content, 20);
    let wrap_width = 400.0;
    let max_height = if options.new_layout { 175.0 } else { 335.0 };
    let mut font_size: i32 = if options.new_layout { 65 } else { 50 };
    let mut lines = options.font.wrap(font_size as f32, &wrapped, wrap_width, true);

    while font_size > 2 {
        let (text_width, text_height) =
            options.font.measure(font_size as f32, &lines, 1.0);

        if text_width <= wrap_width && text_height <= max_height {
            break;
        }

        font_size -= 2;
        lines = options.font.wrap(font_size as f32, &wrapped, wrap_width, true);
    }

    let (_, text_height) = options.font.measure(font_size as f32, &lines, 1.0);
    let character_count = wrapped.chars().count();
    if character_count <= 10 {
        font_size = font_size.min(60);
    } else if character_count <= 20 {
        font_size = font_size.min(50);
    }

    let text_center_y = if options.new_layout { y + 200.0 } else { y };
    options.font.draw_centered(
        &mut canvas,
        &lines,
        x,
        text_center_y,
        font_size as f32,
        0.925,
        fill_color,
    );

    let display_name = if options.new_layout {
        options.display_name.clone()
    } else {
        format!("- {}", options.display_name)
    };
    let display_size = if options.new_layout { 38.0 } else { 32.0 };
    let display_lines = options
        .font
        .wrap(display_size, &display_name, 400.0, true);
    let display_y = if options.new_layout {
        y + 330.0
    } else {
        y + 20.0 + text_height / 2.0
    };
    options.font.draw_centered(
        &mut canvas,
        &display_lines,
        x,
        display_y,
        display_size,
        1.0,
        fill_color,
    );

    let username_size = if options.new_layout { 26.0 } else { 22.0 };
    let username_lines = options
        .font
        .wrap(username_size, &format!("@{}", options.username), 100.0, true);
    let username_y = if options.new_layout {
        y + 355.0
    } else {
        y + 45.0 + text_height / 2.0
    };
    options.font.draw_centered(
        &mut canvas,
        &username_lines,
        x,
        username_y,
        username_size,
        1.0,
        muted_color,
    );

    let footer = "bore.breed.rip";
    let footer_lines = options.font.wrap(24.0, footer, 100.0, true);
    let footer_x = if options.flip {
        70.0
    } else if options.new_layout {
        545.0
    } else {
        815.0
    };
    let footer_y = if options.new_layout { y + 355.0 } else { 435.0 };
    options.font.draw_centered(
        &mut canvas,
        &footer_lines,
        footer_x,
        footer_y,
        24.0,
        1.0,
        muted_color,
    );

    if options.new_layout {
        let rule = options.font.wrap(33.0, "___________", 100.0, true);
        options
            .font
            .draw_centered(&mut canvas, &rule, x, y + 290.0, 33.0, 1.0, fill_color);
    }

    canvas
}

/// Wrap text to a rough column budget before the pixel-width wrapping pass,
/// mirroring heist's `wrappedtextemoji` behaviour for plain text.
fn wrap_columns(text: &str, width: usize) -> String {
    let mut lines = Vec::new();

    for paragraph in text.split('\n') {
        let mut current = String::new();

        for word in paragraph.split_whitespace() {
            let current_len = current.chars().count();

            if !current.is_empty() && current_len + 1 + word.chars().count() > width {
                lines.push(std::mem::take(&mut current));
            }

            if !current.is_empty() {
                current.push(' ');
            }

            current.push_str(word);
        }

        lines.push(current);
    }

    lines.join("\n")
}

fn gradient_overlay(
    avatar: &RgbaImage,
    color_white: bool,
    transparency: i32,
    flip: bool,
    new_layout: bool,
) -> RgbaImage {
    let mut image = avatar.clone();
    enhance(&mut image);
    let (width, height) = image.dimensions();
    let base = if color_white { 255_u8 } else { 0_u8 };
    let square = width == height;

    for y in 0..height {
        for x in 0..width {
            let index = if new_layout {
                if square {
                    width as i32 - 1 - y as i32
                } else {
                    x as i32
                }
            } else if flip {
                x as i32
            } else {
                width as i32 - 1 - x as i32
            };
            let alpha = ((transparency - index) & 0xFF) as u8;
            let mix = alpha as f32 / 255.0;
            let pixel = image.get_pixel_mut(x, y);

            for channel in 0..3 {
                pixel[channel] =
                    (base as f32 * mix + pixel[channel] as f32 * (1.0 - mix)).round() as u8;
            }

            pixel[3] = 255;
        }
    }

    image
}

/// Approximate heist's `Imgenhance`: sharpness 2.0 (unsharp), contrast 1.5
/// around the mean luma, then brightness 1.2.
fn enhance(image: &mut RgbaImage) {
    let smoothed = box_blur(image);

    for (pixel, blurred) in image.pixels_mut().zip(smoothed.pixels()) {
        for channel in 0..3 {
            let value = 2.0 * pixel[channel] as f32 - blurred[channel] as f32;
            pixel[channel] = value.clamp(0.0, 255.0).round() as u8;
        }
    }

    let mean = mean_luma(image);

    for pixel in image.pixels_mut() {
        for channel in 0..3 {
            let value = mean + (pixel[channel] as f32 - mean) * 1.5;
            pixel[channel] = value.clamp(0.0, 255.0).round() as u8;
        }
    }

    for pixel in image.pixels_mut() {
        for channel in 0..3 {
            pixel[channel] = (pixel[channel] as f32 * 1.2).clamp(0.0, 255.0).round() as u8;
        }
    }
}

fn box_blur(image: &RgbaImage) -> RgbaImage {
    let (width, height) = image.dimensions();
    let mut output = image.clone();

    for y in 0..height {
        for x in 0..width {
            let mut sum = [0_u32; 3];
            let mut count = 0_u32;

            for dy in -1_i32..=1 {
                for dx in -1_i32..=1 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;

                    if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                        continue;
                    }

                    let pixel = image.get_pixel(nx as u32, ny as u32);
                    for channel in 0..3 {
                        sum[channel] += pixel[channel] as u32;
                    }
                    count += 1;
                }
            }

            let pixel = output.get_pixel_mut(x, y);
            for channel in 0..3 {
                pixel[channel] = (sum[channel] / count) as u8;
            }
        }
    }

    output
}

fn luma(pixel: &Rgba<u8>) -> f32 {
    0.299 * pixel[0] as f32 + 0.587 * pixel[1] as f32 + 0.114 * pixel[2] as f32
}

fn mean_luma(image: &RgbaImage) -> f32 {
    let count = (image.width() * image.height()).max(1) as f32;
    image.pixels().map(luma).sum::<f32>() / count
}

fn grayscale(image: &RgbaImage) -> RgbaImage {
    let mut output = RgbaImage::new(image.width(), image.height());

    for (destination, source) in output.pixels_mut().zip(image.pixels()) {
        let value = luma(source).round().clamp(0.0, 255.0) as u8;
        *destination = Rgba([value, value, value, 255]);
    }

    output
}

fn brighten(image: &mut RgbaImage, factor: f32) {
    for pixel in image.pixels_mut() {
        for channel in 0..3 {
            pixel[channel] = (pixel[channel] as f32 * factor)
                .clamp(0.0, 255.0)
                .round() as u8;
        }
    }
}

fn pixelate(image: &RgbaImage) -> RgbaImage {
    let (width, height) = image.dimensions();
    let small = imageops::resize(
        image,
        (width / 10).max(1),
        (height / 10).max(1),
        FilterType::Nearest,
    );
    imageops::resize(&small, width, height, FilterType::Nearest)
}

fn solarize(image: &mut RgbaImage) {
    for pixel in image.pixels_mut() {
        for channel in 0..3 {
            if pixel[channel] > 128 {
                pixel[channel] = 255 - pixel[channel];
            }
        }
    }
}

fn caption_frame(frame: &RgbaImage, caption: &str, font: &TextFont) -> RgbaImage {
    let (width, height) = frame.dimensions();
    let caption_height = ((height as f32 * 0.25) as u32).clamp(50, 350);
    let mut canvas = RgbaImage::from_pixel(
        width,
        height + caption_height,
        Rgba([255, 255, 255, 255]),
    );
    imageops::overlay(&mut canvas, frame, 0, caption_height as i64);

    if caption.is_empty() {
        return canvas;
    }

    let max_width = width as f32 * 0.9;
    let max_height = caption_height as f32 * 0.85;
    let mut size = (max_width * 0.2).min(100.0);

    while size > 10.0 {
        let lines = font.wrap(size, caption, max_width, false);
        let (text_width, text_height) = font.measure(size, &lines, 1.0);

        if text_width <= max_width * 0.95 && text_height <= max_height * 0.9 {
            break;
        }

        size -= 2.0;
    }

    if size <= 10.0 {
        size = 20.0;
    }

    let lines = font.wrap(size, caption, max_width, false);
    font.draw_centered(
        &mut canvas,
        &lines,
        width as f32 / 2.0,
        caption_height as f32 / 2.0,
        size,
        1.0,
        Rgba([0, 0, 0, 255]),
    );

    canvas
}

fn render_gif(bytes: &[u8], caption: &str, font: &TextFont) -> Result<Vec<u8>, ApiError> {
    let decoder =
        GifDecoder::new(Cursor::new(bytes)).map_err(|_| ApiError::bad_request("invalid GIF"))?;
    let frames = decoder
        .into_frames()
        .collect_frames()
        .map_err(|_| ApiError::bad_request("invalid GIF"))?;

    if frames.is_empty() {
        return Err(ApiError::bad_request("GIF has no frames"));
    }

    let mut output = Vec::new();

    {
        let mut encoder = GifEncoder::new(&mut output);

        for frame in frames {
            let delay = frame.delay();
            let buffer = frame.into_buffer();
            check_dimensions(buffer.width(), buffer.height())?;
            let processed = caption_frame(&buffer, caption, font);
            encoder
                .encode_frame(Frame::from_parts(processed, 0, 0, delay))
                .map_err(|error| internal(format!("failed to encode GIF: {error}")))?;
        }
    }

    Ok(output)
}
