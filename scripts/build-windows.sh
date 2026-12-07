#!/usr/bin/env bash
set -euo pipefail
cd /workspace
mkdir -p build/tmp build/downloads build/openssl-windows
read -r openssl_version openssl_sha256 < <(jq -er '.desktop | [.windows_openssl, .windows_openssl_sha256] | @tsv' dependencies.json)
if [[ ! "$openssl_version" =~ ^3\.5\.[0-9]+$ || ! "$openssl_sha256" =~ ^[0-9a-f]{64}$ ]]; then
  echo 'Invalid OpenSSL source pin' >&2
  exit 1
fi
openssl_archive="build/downloads/openssl-$openssl_version.tar.gz"
trap 'rm -f -- "$openssl_archive.part"' EXIT
if [ -f "$openssl_archive" ]; then
  printf '%s  %s\n' "$openssl_sha256" "$openssl_archive" | sha256sum --check
fi
openssl_identity="$openssl_version:$openssl_sha256"
openssl_cached_identity=$(cat build/openssl-windows/.source-pin 2>/dev/null || true)
if { [ ! -f build/openssl-windows/lib64/libcrypto.a ] && [ ! -f build/openssl-windows/lib/libcrypto.a ]; } || [ "$openssl_cached_identity" != "$openssl_identity" ] || [ ! -f build/openssl-source/LICENSE.txt ]; then
  if [ ! -f "$openssl_archive" ]; then
    curl --fail --location --retry 3 --connect-timeout 20 --max-time 120 \
      --output "$openssl_archive.part" \
      "https://github.com/openssl/openssl/releases/download/openssl-$openssl_version/openssl-$openssl_version.tar.gz"
    printf '%s  %s\n' "$openssl_sha256" "$openssl_archive.part" | sha256sum --check
    mv -- "$openssl_archive.part" "$openssl_archive"
  fi
  rm -rf build/openssl-source build/openssl-windows
  mkdir -p build/openssl-source
  tar -xf "$openssl_archive" -C build/openssl-source --strip-components=1
  (cd build/openssl-source && CROSS_COMPILE=x86_64-w64-mingw32- ./Configure mingw64 no-shared no-tests --prefix=/workspace/build/openssl-windows && make -j4 && make install_sw)
  printf '%s\n' "$openssl_identity" > build/openssl-windows/.source-pin
fi
ssl_lib="$PWD/build/openssl-windows/lib64"
if [ ! -d "$ssl_lib" ]; then ssl_lib="$PWD/build/openssl-windows/lib"; fi
bash scripts/build-capture-deps.sh windows
cmake -S native -B build/native-windows -DCMAKE_BUILD_TYPE=Release -DCMAKE_SYSTEM_NAME=Windows \
  -DCAPTURE_PREFIX="$PWD/build/capture-windows/install" \
  -DCMAKE_C_COMPILER=x86_64-w64-mingw32-gcc -DCMAKE_CXX_COMPILER=x86_64-w64-mingw32-g++ \
  -DOPENSSL_ROOT_DIR="$PWD/build/openssl-windows" -DOPENSSL_INCLUDE_DIR="$PWD/build/openssl-windows/include" \
  -DOPENSSL_CRYPTO_LIBRARY="$ssl_lib/libcrypto.a" -DOPENSSL_SSL_LIBRARY="$ssl_lib/libssl.a" \
  -DCMAKE_EXE_LINKER_FLAGS='-static -lcrypt32 -lws2_32 -lbcrypt'
cmake --build build/native-windows -j4
bash scripts/bundle-local-capture.sh windows
export GAMEROOM_LOCAL_CAPTURE_DIR="$PWD/build/local-runtime-windows"
export GAMEROOM_CAPTURE_BUILD="$PWD/build/native-windows"
export OPENSSL_DIR="$PWD/build/openssl-windows" OPENSSL_LIB_DIR="$ssl_lib" OPENSSL_STATIC=1
export PKG_CONFIG_ALLOW_CROSS=1
cargo build --locked --manifest-path Cargo.toml --release --target x86_64-pc-windows-gnu
rm -rf build/windows
mkdir -p build/windows
cp build/windows-target/x86_64-pc-windows-gnu/release/Gameroom.exe build/windows/
version="${GAMEROOM_VERSION:-}"
if [ -z "$version" ]; then
  version=$(cargo metadata --offline --locked --no-deps --format-version 1 | jq -er '.packages[] | select(.name == "gameroom") | .version')
fi
printf 'Gameroom %s\n' "$version" > build/windows/VERSION.txt
cp LICENSE build/windows/LICENSE.txt
cp THIRD_PARTY.md build/windows/THIRD_PARTY.txt
cp third_party/moonlight-common-c/LICENSE.txt build/windows/MOONLIGHT-LICENSE.txt
cp third_party/sunshine/LICENSE build/windows/SUNSHINE-LICENSE.txt
cp build/capture-windows/ffmpeg/COPYING.GPLv3 build/windows/FFMPEG-LICENSE.txt
cp build/capture-windows/x264/COPYING build/windows/X264-LICENSE.txt
cp build/capture-windows/opus/COPYING build/windows/OPUS-LICENSE.txt
cp -r build/local-runtime-windows/licenses build/windows/CAPTURE-NOTICES
cp build/openssl-source/LICENSE.txt build/windows/OPENSSL-LICENSE.txt
cp README.md build/windows/README.txt
rm -f build/Gameroom-Windows-x64.zip
(cd build/windows && zip -q -r ../Gameroom-Windows-x64.zip .)
echo 'Windows package: build/Gameroom-Windows-x64.zip'
