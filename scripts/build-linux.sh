#!/usr/bin/env bash
set -euo pipefail
cd /workspace
mkdir -p build/tmp build/logs
cmake -S native -B build/native-linux -DCMAKE_BUILD_TYPE=Release
cmake --build build/native-linux -j4
cargo test --locked --manifest-path Cargo.toml --lib --bin Gameroom
cargo build --locked --manifest-path Cargo.toml --release
rm -rf build/linux
mkdir -p build/linux/lib
cp build/linux-target/release/Gameroom build/linux/
cp build/native-linux/gamestream-client build/linux/
cp /usr/lib/x86_64-linux-gnu/libssl.so.3 /usr/lib/x86_64-linux-gnu/libcrypto.so.3 build/linux/lib/
cp LICENSE build/linux/LICENSE.txt
cp THIRD_PARTY.md build/linux/THIRD_PARTY.txt
cp third_party/moonlight-common-c/LICENSE.txt build/linux/MOONLIGHT-LICENSE.txt
cp /usr/share/doc/libssl3/copyright build/linux/OPENSSL-LICENSE.txt
cp README.md build/linux/README.txt
cat > build/linux/gameroom <<'SH'
#!/bin/sh
app_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
export LD_LIBRARY_PATH="$app_dir/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec "$app_dir/Gameroom" "$@"
SH
chmod +x build/linux/gameroom
version=$(build/linux/gameroom --version)
if [ -n "${GAMEROOM_VERSION:-}" ] && [ "$version" != "Gameroom $GAMEROOM_VERSION" ]; then
  echo 'Built application version does not match the release version' >&2
  exit 1
fi
printf '%s\n' "$version" > build/linux/VERSION.txt
GAMEROOM_DATA=/workspace/build/linux-smoke build/linux/gameroom --smoke-test
tar -czf build/Gameroom-Linux-x64.tar.gz -C build/linux .
echo 'Linux package: build/Gameroom-Linux-x64.tar.gz'
