#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p build/tmp
export TMPDIR="$PWD/build/tmp"
docker compose --profile tools run --build --rm tooling python scripts/update-dependencies.py
