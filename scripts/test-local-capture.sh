#!/usr/bin/env bash
# Disposable desktop capture test. Never captures the host's real desktop.
set -euo pipefail
cd /workspace
bash scripts/build-openssl-linux.sh
export OPENSSL_DIR="$PWD/build/openssl-linux" OPENSSL_LIB_DIR="$PWD/build/openssl-linux/lib64" OPENSSL_INCLUDE_DIR="$PWD/build/openssl-linux/include" OPENSSL_STATIC=1
mkdir -p build/local-capture-smoke build/tmp
test_root="$PWD/build/local-capture-smoke"
export XDG_RUNTIME_DIR="$test_root/runtime"
mkdir -p "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
export PULSE_SERVER="unix:$XDG_RUNTIME_DIR/pulse/native"
cleanup() {
  kill "${fixture_pid:-}" "${tone_pid:-}" "${x_pid:-}" "${pulse_pid:-}" 2>/dev/null || true
}
trap cleanup EXIT
pulseaudio -n --daemonize=no --exit-idle-time=-1 --use-pid-file=no --log-target="file:$test_root/pulse.log" \
  --load="module-native-protocol-unix auth-anonymous=1 socket=$XDG_RUNTIME_DIR/pulse/native" \
  --load="module-null-sink sink_name=gameroom-test norewinds=1" &
pulse_pid=$!
Xvfb :92 -screen 0 1280x720x24 -nolisten tcp > "$test_root/xvfb.log" 2>&1 &
x_pid=$!
export DISPLAY=:92
unset WAYLAND_DISPLAY
export XDG_SESSION_TYPE=x11
sleep 1
ffmpeg -v error -re -f lavfi -i 'sine=frequency=440:sample_rate=48000' -buffer_duration 20 -prebuf 0 -f pulse gameroom-test > "$test_root/tone.log" 2>&1 &
tone_pid=$!
cmake -S native -B build/native-linux -DCAPTURE_PREFIX="$PWD/build/capture-linux/install"
cmake --build build/native-linux -j4
build/native-linux/local-test-desktop &
fixture_pid=$!
bash scripts/bundle-local-capture.sh linux
export GAMEROOM_LOCAL_CAPTURE_DIR="$PWD/build/local-runtime-linux"
export GAMEROOM_DATA="$test_root/profile"
export GAMEROOM_REQUIRE_AUDIO=1
for codec in hevc av1; do
  if build/native-linux/gameroom-local --probe-encoder 640 360 30 3000 "$codec" > "$test_root/unavailable-$codec.stdout" 2> "$test_root/unavailable-$codec.stderr"; then
    echo "Expected unavailable $codec to fail in the isolated GPU-free test container" >&2
    exit 1
  fi
  test ! -s "$test_root/unavailable-$codec.stdout"
  grep -q "Cannot encode requested $codec" "$test_root/unavailable-$codec.stderr"
done
cargo run --locked --example local-capture-smoke
for index in 0 1 2; do
  build/native-linux/check-local-capture "$test_root/capture-$index.gsw" "$test_root/capture-$index.h264"
  ffmpeg -v error -xerror -f h264 -i "$test_root/capture-$index.h264" -f framemd5 -y "$test_root/capture-$index.framemd5"
  awk -F ', ' '!/^#/ { frames[$NF]=1 } END { if (length(frames) < 2) exit 1 }' "$test_root/capture-$index.framemd5"
done
# Capture a window while another window completely covers it. Desktop cropping
# would produce static white pixels; the selected window must keep changing.
kill "$fixture_pid"
build/native-linux/local-test-desktop --window-only &
fixture_pid=$!
sleep 1
GAMEROOM_CAPTURE_WINDOW=1 GAMEROOM_PREPARE_WINDOW=1 GAMEROOM_LOCAL_SMOKE_OUTPUT=/workspace/build/local-window-smoke cargo run --locked --example local-capture-smoke
for index in 0 1 2; do
  build/native-linux/check-local-capture "build/local-window-smoke/capture-$index.gsw" "build/local-window-smoke/capture-$index.h264"
  ffmpeg -v error -xerror -f h264 -i "build/local-window-smoke/capture-$index.h264" -f framemd5 -y "build/local-window-smoke/capture-$index.framemd5"
  awk -F ', ' '!/^#/ { frames[$NF]=1 } END { if (length(frames) < 2) exit 1 }' "build/local-window-smoke/capture-$index.framemd5"
done
GAMEROOM_CAPTURE_WINDOW=1 cargo test --locked --lib local_media_publishes_to_tls_ingest_and_handles_viewer_keyframes -- --ignored
window_target=$(cat build/local-window-smoke/window-target)
kill "$fixture_pid"
wait "$fixture_pid" 2>/dev/null || true
fixture_pid=
if build/native-linux/gameroom-local 640 360 30 4000 h264 --window "$window_target" < <(sleep 5) > build/local-window-smoke/closed.stdout 2> build/local-window-smoke/closed.stderr; then
  echo 'Closed window target unexpectedly captured video' >&2
  exit 1
fi
test ! -s build/local-window-smoke/closed.stdout
grep -Eq 'selected application window|selected window' build/local-window-smoke/closed.stderr
cargo test --locked --lib local_media_publishes_to_tls_ingest_and_handles_viewer_keyframes -- --ignored
echo 'Local desktop/window, occlusion, closed target, Opus audio, codec selection, requested keyframes, restart and shutdown passed.'
