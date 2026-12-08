#!/usr/bin/env bash
# Regenerate native icon assets from the original artwork in the Linux builder.
set -euo pipefail
convert images/icon.webp -resize 512x512 -strip PNG32:images/icon.png
convert images/icon.webp -define icon:auto-resize=256,128,64,48,32,24,16 -strip images/icon.ico
