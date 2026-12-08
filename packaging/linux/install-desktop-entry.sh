#!/usr/bin/env bash
set -euo pipefail
app_dir=$(cd -- "$(dirname -- "$0")" && pwd -P)
exec "$app_dir/gameroom" --install-desktop-entry
