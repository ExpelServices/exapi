FROM rust:1-bookworm AS chef
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential cmake perl pkg-config libclang-dev git \
    && rm -rf /var/lib/apt/lists/*
RUN cargo install cargo-chef --locked
WORKDIR /app

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --recipe-path recipe.json --bin expel-scraper
COPY . .
RUN cargo build --release --bin expel-scraper

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /app/target/release/expel-scraper /usr/local/bin/server
ENV PORT=80
ENTRYPOINT ["/usr/local/bin/server"]
