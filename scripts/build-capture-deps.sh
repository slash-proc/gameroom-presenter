#!/usr/bin/env bash
# Minimal, pinned native encoders. No ffmpeg CLI or scripting runtime is shipped.
set -euo pipefail
cd /workspace
platform=${1:?linux or windows}
case "$platform" in linux|windows) ;; *) exit 2 ;; esac
root="$PWD/build/capture-$platform"
prefix="$root/install"
mkdir -p "$root" build/capture-downloads build/tmp

fetch() {
  local name=$1 url=$2 checksum=$3 archive="/workspace/build/capture-downloads/$1"
  if [ ! -f "$archive" ]; then
    curl --fail --location --retry 3 --connect-timeout 20 --max-time 180 "$url" -o "$archive.part"
    printf '%s  %s\n' "$checksum" "$archive.part" | sha256sum --check
    mv "$archive.part" "$archive"
  fi
  printf '%s  %s\n' "$checksum" "$archive" | sha256sum --check
  rm -rf "$root/$name"
  mkdir -p "$root/$name"
  tar -xf "$archive" -C "$root/$name" --strip-components=1
}

# Rebuild the dependency set whenever these build inputs change.
identity=$(sha256sum scripts/build-capture-deps.sh | cut -d' ' -f1)
if [ "$(cat "$prefix/.source-pin" 2>/dev/null || true)" = "$identity" ]; then exit 0; fi
rm -rf "$prefix"
fetch x264 https://deb.debian.org/debian/pool/main/x/x264/x264_0.164.3095+gitbaee400.orig.tar.gz 8b237e94b08c196a1da22f2f25875f10be4cff3648df4eeff21e00da8f683fc2
fetch opus https://downloads.xiph.org/releases/opus/opus-1.5.2.tar.gz 65c1d2f78b9f2fb20082c38cbe47c951ad5839345876e46941612ee87f9a7ce1
fetch ffmpeg https://ffmpeg.org/releases/ffmpeg-7.1.3.tar.xz f0bf043299db9e3caacb435a712fc541fbb07df613c4b893e8b77e67baf3adbe
fetch nvcodec https://codeload.github.com/FFmpeg/nv-codec-headers/tar.gz/refs/tags/n12.1.14.0 2fefaa227d2a3b4170797796425a59d1dd2ed5fd231db9b4244468ba327acd0b
cross=()
opus_cross=()
ffmpeg_cross=()
hardware=(--enable-vaapi)
if [ "$platform" = windows ]; then
  cross=(--host=x86_64-w64-mingw32 --cross-prefix=x86_64-w64-mingw32-)
  opus_cross=(-DCMAKE_SYSTEM_NAME=Windows -DCMAKE_C_COMPILER=x86_64-w64-mingw32-gcc)
  ffmpeg_cross=(--target-os=mingw32 --arch=x86_64 --cross-prefix=x86_64-w64-mingw32-)
  hardware=(--enable-d3d11va --enable-dxva2 --enable-mediafoundation)
fi
(cd "$root/x264" && ./configure --prefix="$prefix" --enable-static --disable-cli --enable-pic "${cross[@]}" && make -j4 && make install)
cmake -S "$root/opus" -B "$root/opus-build" -DCMAKE_INSTALL_PREFIX="$prefix" -DBUILD_SHARED_LIBS=OFF -DOPUS_BUILD_TESTING=OFF -DOPUS_BUILD_PROGRAMS=OFF -DCMAKE_POSITION_INDEPENDENT_CODE=ON "${opus_cross[@]}"
cmake --build "$root/opus-build" -j4
cmake --install "$root/opus-build"
make -C "$root/nvcodec" PREFIX="$prefix" install
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig"
(cd "$root/ffmpeg" && ./configure --prefix="$prefix" "${ffmpeg_cross[@]}" \
  --pkg-config=pkg-config --pkg-config-flags=--static --extra-cflags="-I$prefix/include" --extra-ldflags="-L$prefix/lib" \
  --disable-autodetect --disable-everything --disable-programs --disable-doc --disable-debug \
  --enable-static --disable-shared --enable-pic --enable-gpl --enable-libx264 \
  --enable-ffnvcodec --enable-nvenc "${hardware[@]}" \
  --enable-encoder=libx264,h264_nvenc,hevc_nvenc,av1_nvenc,h264_vaapi,hevc_vaapi,av1_vaapi,h264_mf,hevc_mf \
  --enable-swscale --disable-avdevice --disable-avformat --disable-avfilter --disable-swresample \
  && make -j4 && make install)
printf '%s\n' "$identity" > "$prefix/.source-pin"
