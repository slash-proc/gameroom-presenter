#!/usr/bin/env bash
set -euo pipefail
cd /workspace
mkdir -p build/tmp build/logs
GAMEROOM_VERSION=$(bash scripts/build-version.sh)
export GAMEROOM_VERSION
echo "Building Gameroom $GAMEROOM_VERSION"
bash scripts/build-openssl-linux.sh
export OPENSSL_DIR="$PWD/build/openssl-linux" OPENSSL_LIB_DIR="$PWD/build/openssl-linux/lib64" OPENSSL_INCLUDE_DIR="$PWD/build/openssl-linux/include" OPENSSL_STATIC=1
bash scripts/build-capture-deps.sh linux
cmake -S native -B build/native-linux -DCMAKE_BUILD_TYPE=Release -DOPENSSL_USE_STATIC_LIBS=TRUE -DOPENSSL_ROOT_DIR="$OPENSSL_DIR" -DOPENSSL_INCLUDE_DIR="$OPENSSL_INCLUDE_DIR" -DOPENSSL_CRYPTO_LIBRARY="$OPENSSL_LIB_DIR/libcrypto.a" -DOPENSSL_SSL_LIBRARY="$OPENSSL_LIB_DIR/libssl.a" -DCAPTURE_PREFIX="$PWD/build/capture-linux/install"
cmake --build build/native-linux -j4
bash scripts/bundle-local-capture.sh linux
export GAMEROOM_LOCAL_CAPTURE_DIR="$PWD/build/local-runtime-linux"
export GAMEROOM_CAPTURE_BUILD="$PWD/build/native-linux"
cargo test --locked --manifest-path Cargo.toml --lib --bin Gameroom
cargo build --locked --manifest-path Cargo.toml --release
rm -rf build/linux
mkdir -p build/linux
cp build/linux-target/release/Gameroom build/linux/gameroom
cp images/icon.png build/linux/gameroom.png
install -m755 packaging/linux/install-desktop-entry.sh build/linux/install-desktop-entry.sh
cp LICENSE build/linux/LICENSE.txt
cp THIRD_PARTY.md build/linux/THIRD_PARTY.txt
cp third_party/moonlight-common-c/LICENSE.txt build/linux/MOONLIGHT-LICENSE.txt
cp third_party/sunshine/LICENSE build/linux/SUNSHINE-LICENSE.txt
cp build/capture-linux/ffmpeg/COPYING.GPLv3 build/linux/FFMPEG-LICENSE.txt
cp build/capture-linux/x264/COPYING build/linux/X264-LICENSE.txt
cp build/capture-linux/opus/COPYING build/linux/OPUS-LICENSE.txt
cp -r build/local-runtime-linux/licenses build/linux/CAPTURE-NOTICES
cp build/openssl-source-linux/LICENSE.txt build/linux/OPENSSL-LICENSE.txt
cp README.md build/linux/README.txt
version=$(build/linux/gameroom --version)
if [ -n "${GAMEROOM_VERSION:-}" ] && [ "$version" != "Gameroom $GAMEROOM_VERSION" ]; then
  echo 'Built application version does not match the release version' >&2
  exit 1
fi
printf '%s\n' "$version" > build/linux/VERSION.txt
GAMEROOM_DATA=/workspace/build/linux-smoke build/linux/gameroom --smoke-test
tar -czf build/Gameroom-Linux-x64.tar.gz -C build/linux .
echo 'Linux package: build/Gameroom-Linux-x64.tar.gz'
