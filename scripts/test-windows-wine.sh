#!/usr/bin/env bash
set -euo pipefail
mkdir -p build/tmp build/wine-prefix build/wine-data
export GAMEROOM_DATA='Z:\workspace\build\wine-data'
timeout 45s xvfb-run -a wine build/windows/Gameroom.exe --smoke-test
