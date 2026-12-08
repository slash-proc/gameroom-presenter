#!/usr/bin/env bash
set -euo pipefail
app_dir=$(cd -- "$(dirname -- "$0")" && pwd -P)
data_dir=${XDG_DATA_HOME:-"$HOME/.local/share"}
test -x "$app_dir/gameroom"

# Escape the quoted Exec argument, then the desktop entry's string value.
exec_path="$app_dir/gameroom"
exec_path=${exec_path//\\/\\\\}
exec_path=${exec_path//\"/\\\"}
exec_path=${exec_path//\$/\\\$}
exec_path=${exec_path//\`/\\\`}
exec_path=${exec_path//%/%%}
exec_path=${exec_path//\\/\\\\}

install -Dm644 "$app_dir/gameroom.png" "$data_dir/icons/hicolor/512x512/apps/gameroom.png"
mkdir -p "$data_dir/applications"
cat > "$data_dir/applications/gameroom.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Gameroom
Comment=Share your desktop or an application window
Exec=/usr/bin/env "$exec_path"
Icon=gameroom
Terminal=false
Categories=AudioVideo;
StartupWMClass=gameroom
EOF
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$data_dir/applications" || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache --ignore-theme-index "$data_dir/icons/hicolor" >/dev/null 2>&1 || true
fi
printf 'Added Gameroom to your application menu. Keep this folder at %s.\n' "$app_dir"
