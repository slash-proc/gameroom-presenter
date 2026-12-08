#!/usr/bin/env bash
set -euo pipefail
cd /workspace
mkdir -p build/downloads build/openssl-linux
# Both platforms use the same verified OpenSSL source pin.
read -r version digest < <(jq -er '.desktop | [.windows_openssl, .windows_openssl_sha256] | @tsv' dependencies.json)
[[ "$version" =~ ^3\.5\.[0-9]+$ && "$digest" =~ ^[0-9a-f]{64}$ ]] || { echo 'Invalid OpenSSL pin' >&2; exit 1; }
archive="build/downloads/openssl-$version.tar.gz"
if [ ! -f "$archive" ]; then
  curl --fail --location --retry 3 --connect-timeout 20 --max-time 120 \
    --output "$archive.linux.part" "https://github.com/openssl/openssl/releases/download/openssl-$version/openssl-$version.tar.gz"
  printf '%s  %s\n' "$digest" "$archive.linux.part" | sha256sum --check
  mv -- "$archive.linux.part" "$archive"
fi
printf '%s  %s\n' "$digest" "$archive" | sha256sum --check
identity="$version:$digest"
if [ "$(cat build/openssl-linux/.source-pin 2>/dev/null || true)" != "$identity" ] || [ ! -f build/openssl-linux/lib64/libcrypto.a ]; then
  rm -rf build/openssl-source-linux build/openssl-linux
  mkdir -p build/openssl-source-linux
  tar -xf "$archive" -C build/openssl-source-linux --strip-components=1
  (cd build/openssl-source-linux && ./Configure linux-x86_64 no-shared no-tests --prefix=/workspace/build/openssl-linux && make -j4 && make install_sw)
  printf '%s\n' "$identity" > build/openssl-linux/.source-pin
fi
