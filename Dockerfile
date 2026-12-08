# syntax=docker/dockerfile:1

# Build the dashboard (Rust compiled to WebAssembly).
# Built on the build machine's platform: the output is the same for every image.
FROM --platform=$BUILDPLATFORM rust:1-slim-bookworm AS dashboard
RUN rustup target add wasm32-unknown-unknown \
    && cargo install wasm-bindgen-cli --version 0.2.130 --locked
WORKDIR /frontend
COPY frontend/ ./
RUN ./build.sh

# Build the gateway.
FROM rust:1-slim-bookworm AS builder
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml rustfmt.toml ./
COPY crates ./crates
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p veilgate-cli \
    && cp target/release/veilgate /usr/local/bin/veilgate

# The gateway serves the API and the built dashboard from one port.
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl libssl3 \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=builder /usr/local/bin/veilgate /usr/local/bin/veilgate
COPY --from=dashboard /frontend/dist ./frontend/dist

RUN useradd --system --uid 1000 --home-dir /app veilgate \
    && mkdir -p /app/data && chown veilgate /app/data
USER veilgate

ENV HOST=0.0.0.0 \
    PORT=7126 \
    USAGE_DB_PATH=/app/data/veilgate.db \
    STATIC_DIR=/app/frontend/dist
VOLUME /app/data
EXPOSE 7126
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s \
    CMD curl -fsS "http://127.0.0.1:${PORT}/health" >/dev/null || exit 1
ENTRYPOINT ["veilgate"]
CMD ["serve"]
