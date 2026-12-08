FROM rust:1.98.0-slim-trixie AS windows-builder
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake mingw-w64 perl curl jq git pkg-config libssl-dev zip nasm && rm -rf /var/lib/apt/lists/*
RUN rustup target add x86_64-pc-windows-gnu
WORKDIR /workspace
ENV TMPDIR=/workspace/build/tmp CARGO_HOME=/workspace/build/cargo-home CARGO_TARGET_DIR=/workspace/build/windows-target
ENV CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
CMD ["bash", "scripts/build-windows.sh"]

FROM windows-builder AS wine-check
RUN apt-get update && apt-get install -y --no-install-recommends wine wine64 xvfb xauth && rm -rf /var/lib/apt/lists/*
ENV WINEPREFIX=/workspace/build/wine-prefix WINEDEBUG=-all
CMD ["bash", "scripts/test-windows-wine.sh"]

FROM rust:1.98.0-slim-bookworm AS linux-builder
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake pkg-config libssl-dev libx11-dev libxkbcommon-dev libxkbcommon-x11-0 libxi-dev libxrandr-dev libxcursor-dev libgl1-mesa-dev libgl1-mesa-dri xvfb xauth imagemagick fonts-dejavu-core curl git jq perl nasm libva-dev libdrm-dev libpulse-dev libxfixes-dev libxcomposite-dev libpipewire-0.3-dev libpipewire-0.3-modules libglib2.0-dev pulseaudio ffmpeg && rm -rf /var/lib/apt/lists/*
WORKDIR /workspace
ENV TMPDIR=/workspace/build/tmp CARGO_HOME=/workspace/build/cargo-home CARGO_TARGET_DIR=/workspace/build/linux-target LIBGL_ALWAYS_SOFTWARE=1 \
    OPENSSL_DIR=/workspace/build/openssl-linux OPENSSL_LIB_DIR=/workspace/build/openssl-linux/lib64 OPENSSL_INCLUDE_DIR=/workspace/build/openssl-linux/include OPENSSL_STATIC=1
CMD ["bash", "scripts/build-linux.sh"]

# Build/release tools only; not included in the native application packages.
FROM debian:trixie-slim AS tooling
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates curl jq && rm -rf /var/lib/apt/lists/*
WORKDIR /workspace
ENV TMPDIR=/workspace/build/tmp
