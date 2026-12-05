FROM rust:1.98.0-slim-trixie AS windows-builder
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake ninja-build mingw-w64 perl curl python3 pkg-config libssl-dev zip && rm -rf /var/lib/apt/lists/*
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
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake pkg-config libssl-dev libx11-dev libxkbcommon-dev libxkbcommon-x11-0 libxi-dev libxrandr-dev libxcursor-dev libgl1-mesa-dev libgl1-mesa-dri xvfb xauth imagemagick fonts-dejavu-core && rm -rf /var/lib/apt/lists/*
WORKDIR /workspace
ENV TMPDIR=/workspace/build/tmp CARGO_HOME=/workspace/build/cargo-home CARGO_TARGET_DIR=/workspace/build/linux-target LIBGL_ALWAYS_SOFTWARE=1
CMD ["bash", "scripts/build-linux.sh"]

# These stages preserve the original development sender. The desktop packages
# above are standalone native applications and do not use this Python runtime.
FROM debian:trixie-slim AS native
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake libssl-dev && rm -rf /var/lib/apt/lists/*
WORKDIR /src
ENV TMPDIR=/src/build/tmp
RUN mkdir -p build/tmp
COPY third_party/moonlight-common-c ./third_party/moonlight-common-c
COPY native ./native
RUN cmake -S native -B build/native -DCMAKE_BUILD_TYPE=Release && cmake --build build/native -j2

FROM python:3.14-slim-trixie AS legacy-relay
RUN apt-get update && apt-get install -y --no-install-recommends libssl3t64 ffmpeg ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /app
ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1 TMPDIR=/app/build/tmp
ENV GAMESTREAM_CLIENT=/app/build/native/gamestream-client
COPY legacy/requirements.txt ./requirements.txt
RUN pip install --no-cache-dir -r requirements.txt
COPY legacy/relay ./relay
COPY --from=native /src/build/native/gamestream-client ./build/native/gamestream-client
RUN mkdir -p build/tmp build/demo data/tls data/pairing
CMD ["python", "-m", "relay.app", "stream"]

FROM python:3.14-slim-trixie AS tooling
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /workspace
ENV TMPDIR=/workspace/build/tmp
