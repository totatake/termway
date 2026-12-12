# Static x86_64-unknown-linux-musl build environment for termway.
# Alpine provides pixman-static and libxkbcommon-static packages so the resulting
# binary has zero dynamic libc/pixman/xkbcommon runtime dependencies.
FROM rust:1-alpine3.20 AS builder

RUN apk add --no-cache \
    build-base \
    musl-dev \
    pkgconf \
    pixman-dev \
    pixman-static \
    libxkbcommon-dev \
    libxkbcommon-static \
    binutils \
 && rustup target add x86_64-unknown-linux-musl

WORKDIR /src
COPY . .

ENV PKG_CONFIG_ALL_STATIC=1
ENV RUSTFLAGS="-C target-feature=+crt-static"

RUN cargo build --release --locked --target x86_64-unknown-linux-musl \
 && strip target/x86_64-unknown-linux-musl/release/termway \
 && mkdir -p /out \
 && cp target/x86_64-unknown-linux-musl/release/termway /out/termway

FROM scratch AS export
COPY --from=builder /out/termway /termway
