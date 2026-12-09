#!/usr/bin/env bash
set -euo pipefail
cd /workspace
platform=${1:?linux or windows}
destination="build/local-runtime-$platform"
rm -rf "$destination"
mkdir -p "$destination"
mkdir -p "$destination/licenses"
cp LICENSE "$destination/licenses/Gameroom.txt"
cp THIRD_PARTY.md "$destination/licenses/THIRD_PARTY.md"
cp third_party/sunshine/LICENSE "$destination/licenses/Sunshine.txt"
cp "build/capture-$platform/ffmpeg/COPYING.GPLv2" "$destination/licenses/FFmpeg-GPLv2.txt"
cp "build/capture-$platform/ffmpeg/COPYING.GPLv3" "$destination/licenses/FFmpeg-GPLv3.txt"
cp "build/capture-$platform/x264/COPYING" "$destination/licenses/x264.txt"
cp "build/capture-$platform/opus/COPYING" "$destination/licenses/Opus.txt"
cp -r "build/capture-$platform/nvcodec/include/ffnvcodec" "$destination/licenses/nvidia-headers"
if [ "$platform" = windows ]; then
  cp build/native-windows/gameroom-local.exe "$destination/"
  x86_64-w64-mingw32-strip "$destination/gameroom-local.exe"
  # The Windows helper is linked statically, except for Windows system DLLs.
else
  cp build/native-linux/gameroom-local "$destination/"
  dependencies() {
    ldd "$1" | awk '/=> \// { print $3 }' | while IFS= read -r library; do
      case "$(basename "$library")" in
        libc.so.*|libm.so.*|libpthread.so.*|libdl.so.*|librt.so.*) continue ;;
      esac
      cp -L "$library" "$destination/"
      package=$(dpkg-query -S "*/$(basename "$library")" | sed -n '1s/: \/.*//p')
      if [ -n "$package" ] && [ -f "/usr/share/doc/${package%%:*}/copyright" ]; then
        cp "/usr/share/doc/${package%%:*}/copyright" "$destination/licenses/${package%%:*}.txt"
      fi
    done
  }
  dependencies build/native-linux/gameroom-local
  # Optional runtime-loaded audio and PipeWire support use the same private
  # directory as the helper, with driver/compositor access left to the host.
  for library in /usr/lib/x86_64-linux-gnu/libpulse-simple.so.0 \
    /usr/lib/x86_64-linux-gnu/spa-0.2/support/libspa-support.so \
    /usr/lib/x86_64-linux-gnu/spa-0.2/support/libspa-dbus.so \
    /usr/lib/x86_64-linux-gnu/spa-0.2/audioconvert/libspa-audioconvert.so; do
    dependencies "$library"
  done
  cp -L /usr/lib/x86_64-linux-gnu/libpulse-simple.so.0 "$destination/"
  mkdir -p "$destination/spa-0.2/support" "$destination/spa-0.2/audioconvert"
  cp /usr/lib/x86_64-linux-gnu/spa-0.2/support/libspa-support.so "$destination/spa-0.2/support/"
  cp /usr/lib/x86_64-linux-gnu/spa-0.2/support/libspa-dbus.so "$destination/spa-0.2/support/"
  cp /usr/lib/x86_64-linux-gnu/spa-0.2/audioconvert/libspa-audioconvert.so "$destination/spa-0.2/audioconvert/"
  cp /usr/share/doc/libpulse0/copyright "$destination/licenses/libpulse0.txt"
  cp /usr/share/doc/libspa-0.2-modules/copyright "$destination/licenses/libspa-0.2-modules.txt"
  # PipeWire loads these at context creation and node export, outside ldd's
  # dependency graph. Use modules from the same package as the bundled library
  # rather than loading a different version from the user's desktop.
  mkdir -p "$destination/pipewire-0.3" "$destination/pipewire"
  for module in libpipewire-module-protocol-native.so libpipewire-module-client-node.so libpipewire-module-adapter.so; do
    library="/usr/lib/x86_64-linux-gnu/pipewire-0.3/$module"
    dependencies "$library"
    cp "$library" "$destination/pipewire-0.3/"
  done
  cp native/pipewire/gameroom-client.conf "$destination/pipewire/"
  cp /usr/share/doc/libpipewire-0.3-modules/copyright "$destination/licenses/libpipewire-0.3-modules.txt"
  strip "$destination/gameroom-local"
fi
(cd "$destination" && find . -type f ! -name manifest ! -name identity -print0 | sort -z | xargs -0 sha256sum > manifest && sha256sum manifest | cut -d' ' -f1 > identity)
