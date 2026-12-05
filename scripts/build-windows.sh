#!/usr/bin/env bash
set -euo pipefail
cd /workspace
mkdir -p build/tmp build/windows build/downloads build/openssl-windows
read -r openssl_version openssl_sha256 < <(python3 - <<'PY'
import json,re
pin=json.load(open('dependencies.json'))['desktop']
version=pin['windows_openssl']; digest=pin['windows_openssl_sha256']
assert re.fullmatch(r'3\.5\.[0-9]+',version) and re.fullmatch(r'[0-9a-f]{64}',digest)
print(version,digest)
PY
)
openssl_identity="$openssl_version:$openssl_sha256"
openssl_cached_identity=$(cat build/openssl-windows/.source-pin 2>/dev/null || true)
if { [ ! -f build/openssl-windows/lib64/libcrypto.a ] && [ ! -f build/openssl-windows/lib/libcrypto.a ]; } || [ "$openssl_cached_identity" != "$openssl_identity" ]; then
  python3 scripts/fetch-openssl.py
  rm -rf build/openssl-source build/openssl-windows
  mkdir -p build/openssl-source
  tar -xf "build/downloads/openssl-$openssl_version.tar.gz" -C build/openssl-source --strip-components=1
  (cd build/openssl-source && CROSS_COMPILE=x86_64-w64-mingw32- ./Configure mingw64 no-shared no-tests --prefix=/workspace/build/openssl-windows && make -j4 && make install_sw)
  printf '%s\n' "$openssl_identity" > build/openssl-windows/.source-pin
fi
ssl_lib="$PWD/build/openssl-windows/lib64"
if [ ! -d "$ssl_lib" ]; then ssl_lib="$PWD/build/openssl-windows/lib"; fi
cmake -S native -B build/native-windows -DCMAKE_BUILD_TYPE=Release -DCMAKE_SYSTEM_NAME=Windows \
  -DCMAKE_C_COMPILER=x86_64-w64-mingw32-gcc -DCMAKE_CXX_COMPILER=x86_64-w64-mingw32-g++ \
  -DOPENSSL_ROOT_DIR="$PWD/build/openssl-windows" -DOPENSSL_INCLUDE_DIR="$PWD/build/openssl-windows/include" \
  -DOPENSSL_CRYPTO_LIBRARY="$ssl_lib/libcrypto.a" -DOPENSSL_SSL_LIBRARY="$ssl_lib/libssl.a" \
  -DCMAKE_EXE_LINKER_FLAGS='-static -lcrypt32 -lws2_32 -lbcrypt'
cmake --build build/native-windows -j4
cp build/native-windows/gamestream-client.exe build/windows/
export OPENSSL_DIR="$PWD/build/openssl-windows" OPENSSL_LIB_DIR="$ssl_lib" OPENSSL_STATIC=1
export PKG_CONFIG_ALLOW_CROSS=1
cargo build --locked --manifest-path Cargo.toml --release --target x86_64-pc-windows-gnu
cp build/windows-target/x86_64-pc-windows-gnu/release/Gameroom.exe build/windows/
rm -f build/windows/Screenroom.exe
for dll in libgcc_s_seh-1.dll libstdc++-6.dll libwinpthread-1.dll; do
  dll_path=$(x86_64-w64-mingw32-gcc -print-file-name="$dll")
  if [ -f "$dll_path" ]; then cp "$dll_path" build/windows/; fi
done
cp LICENSE build/windows/LICENSE.txt
cp THIRD_PARTY.md build/windows/THIRD_PARTY.txt
cp third_party/moonlight-common-c/LICENSE.txt build/windows/MOONLIGHT-LICENSE.txt
cp build/openssl-source/LICENSE.txt build/windows/OPENSSL-LICENSE.txt
cp README.md build/windows/README.txt
(cd build/windows && zip -q -r ../Gameroom-Windows-x64.zip .)
echo 'Windows package: build/Gameroom-Windows-x64.zip'
