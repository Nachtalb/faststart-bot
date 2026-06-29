# syntax=docker/dockerfile:1.7

# ── ffmpeg: prebuilt fully-static binary, designed to be COPYed into scratch ──
FROM mwader/static-ffmpeg:7.1 AS ffmpeg

# ── build: alpine is musl-native, so ring/rustls build cleanly for the
#    fully-static x86_64-unknown-linux-musl target. ──
FROM rust:1-alpine AS builder
WORKDIR /app
RUN apk add --no-cache musl-dev
ENV RUSTFLAGS="-C target-feature=+crt-static"

# Cache the dependency layer across source-only edits.
COPY Cargo.toml Cargo.lock* ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs \
    && cargo build --release --target x86_64-unknown-linux-musl \
    && rm -rf src target/x86_64-unknown-linux-musl/release/deps/faststart_bot*

COPY src ./src
RUN cargo build --release --target x86_64-unknown-linux-musl \
    && strip target/x86_64-unknown-linux-musl/release/faststart-bot

# Stage to prepare a tmp dir we can hand to a non-root scratch container.
RUN mkdir -p /rootfs/tmp && chmod 1777 /rootfs/tmp

# ── runtime: scratch. Only the two static binaries + a writable /tmp. ──
FROM scratch
COPY --from=builder /rootfs/tmp /tmp
COPY --from=ffmpeg  /ffmpeg /usr/local/bin/ffmpeg
COPY --from=builder /app/target/x86_64-unknown-linux-musl/release/faststart-bot /usr/local/bin/faststart-bot

USER 10001:10001
ENV RUST_LOG=info
ENTRYPOINT ["/usr/local/bin/faststart-bot"]
