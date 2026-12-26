use ab_glyph::{point, Font as _, FontVec, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};

/// A loaded font with the small set of text operations the image endpoints
/// need: measuring, wrapping and blending glyph outlines into an image.
pub struct TextFont {
    font: FontVec,
}

impl TextFont {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        FontVec::try_from_vec(bytes.to_vec())
            .map(|font| Self { font })
            .map_err(|error| format!("{error:?}"))
    }

    pub fn advance(&self, size: f32, ch: char) -> f32 {
        let scaled = self.font.as_scaled(PxScale::from(size));
        let id = scaled.glyph_id(ch);
        scaled.h_advance(id)
    }

    pub fn line_width(&self, size: f32, line: &str) -> f32 {
        let scaled = self.font.as_scaled(PxScale::from(size));
        line.chars()
            .map(|ch| {
                let id = scaled.glyph_id(ch);
                scaled.h_advance(id)
            })
            .sum()
    }

    pub fn line_height(&self, size: f32) -> f32 {
        let scaled = self.font.as_scaled(PxScale::from(size));
        scaled.ascent() - scaled.descent() + scaled.line_gap()
    }

    /// Wrap each paragraph to `max_width` pixels. `break_chars` breaks inside
    /// words (heist's `WrapStyle.Character`); otherwise wrapping happens at
    /// whitespace (`WrapStyle.Word`).
    pub fn wrap(&self, size: f32, text: &str, max_width: f32, break_chars: bool) -> Vec<String> {
        let mut lines = Vec::new();

        for paragraph in text.split('\n') {
            if paragraph.is_empty() {
                lines.push(String::new());
                continue;
            }

            if break_chars {
                let mut current = String::new();

                for ch in paragraph.chars() {
                    let candidate =
                        self.line_width(size, &current) + self.advance(size, ch);

                    if candidate > max_width && !current.is_empty() {
                        lines.push(std::mem::take(&mut current));
                    }

                    current.push(ch);
                }

                lines.push(current);
            } else {
                let mut current = String::new();

                for word in paragraph.split_whitespace() {
                    let candidate = if current.is_empty() {
                        word.to_string()
                    } else {
                        format!("{current} {word}")
                    };

                    if self.line_width(size, &candidate) > max_width && !current.is_empty() {
                        lines.push(std::mem::take(&mut current));
                        current = word.to_string();
                    } else {
                        current = candidate;
                    }
                }

                if !current.is_empty() {
                    lines.push(current);
                }
            }
        }

        if lines.is_empty() {
            lines.push(String::new());
        }

        lines
    }

    pub fn measure(&self, size: f32, lines: &[String], spacing: f32) -> (f32, f32) {
        let width = lines
            .iter()
            .map(|line| self.line_width(size, line))
            .fold(0.0_f32, f32::max);
        let height = lines.len() as f32 * self.line_height(size) * spacing;
        (width, height)
    }

    /// Draw `lines` centered on `(center_x, center_y)`.
    pub fn draw_centered(
        &self,
        image: &mut RgbaImage,
        lines: &[String],
        center_x: f32,
        center_y: f32,
        size: f32,
        spacing: f32,
        color: Rgba<u8>,
    ) {
        let line_height = self.line_height(size) * spacing;
        let total_height = line_height * lines.len() as f32;
        let mut top = center_y - total_height / 2.0;
        let scale = PxScale::from(size);
        let scaled = self.font.as_scaled(scale);
        let ascent = scaled.ascent();

        for line in lines {
            let width = self.line_width(size, line);
            let baseline = top + ascent;
            let mut caret = center_x - width / 2.0;

            for ch in line.chars() {
                let glyph_id = scaled.glyph_id(ch);
                let glyph = glyph_id.with_scale_and_position(scale, point(caret, baseline));

                if let Some(outlined) = self.font.outline_glyph(glyph) {
                    let bounds = outlined.px_bounds();
                    let color_alpha = color[3] as f32 / 255.0;

                    outlined.draw(|gx, gy, coverage| {
                        let px = bounds.min.x as i32 + gx as i32;
                        let py = bounds.min.y as i32 + gy as i32;

                        if px < 0 || py < 0 {
                            return;
                        }

                        let (px, py) = (px as u32, py as u32);

                        if px >= image.width() || py >= image.height() {
                            return;
                        }

                        let alpha = (coverage * color_alpha).clamp(0.0, 1.0);
                        if alpha <= 0.0 {
                            return;
                        }

                        let pixel = image.get_pixel_mut(px, py);
                        let existing = pixel[3] as f32 / 255.0;
                        let out_alpha = alpha + existing * (1.0 - alpha);

                        for channel in 0..3 {
                            let source = color[channel] as f32;
                            let destination = pixel[channel] as f32;
                            let blended = (source * alpha
                                + destination * existing * (1.0 - alpha))
                                / out_alpha;
                            pixel[channel] = blended.round().clamp(0.0, 255.0) as u8;
                        }

                        pixel[3] = (out_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                    });
                }

                caret += scaled.h_advance(glyph_id);
            }

            top += line_height;
        }
    }
}
