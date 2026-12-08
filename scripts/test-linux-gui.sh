#!/usr/bin/env bash
set -euo pipefail
cd /workspace
mkdir -p build/tmp build/gui-preview build/linux-preview
export GAMEROOM_DATA=/workspace/build/linux-preview
export XDG_DATA_HOME=/workspace/build/linux-preview/desktop
xvfb-run -a -s '-screen 0 1280x1200x24' bash -c '
  set -e
  build/linux/gameroom >build/logs/linux-gui.log 2>&1 &
  app_pid=$!
  trap "kill $app_pid 2>/dev/null || true" EXIT
  sleep 4
  kill -0 "$app_pid"
  import -window Gameroom build/gui-preview/gameroom-linux.png
  sleep 1
'
echo 'GUI screenshot: build/gui-preview/gameroom-linux.png'
