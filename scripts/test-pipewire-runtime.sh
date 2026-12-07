#!/usr/bin/env bash
# Run after the Linux build, including in the tooling image (no system PipeWire).
set -euo pipefail
cd /workspace
root="$PWD/build/local-runtime-linux"
check="$PWD/build/pipewire-runtime-check"
mkdir -p "$check/empty"

# Reproduce the incomplete bundle: the client library alone cannot create a
# context without configuration or the modules loaded outside ldd's graph.
if env LD_LIBRARY_PATH="$root" SPA_PLUGIN_DIR="$root/spa-0.2" \
  PIPEWIRE_CONFIG_DIR="$check/empty" PIPEWIRE_CONFIG_NAME=gameroom-client.conf \
  PIPEWIRE_MODULE_DIR="$check/empty" PIPEWIRE_CONFIG_PREFIX= \
  "$root/gameroom-local" --pipewire-smoke-test > "$check/missing-config.out" 2> "$check/missing-config.log"; then
  echo 'Missing PipeWire configuration unexpectedly passed' >&2
  exit 1
fi
if env LD_LIBRARY_PATH="$root" SPA_PLUGIN_DIR="$root/spa-0.2" \
  PIPEWIRE_CONFIG_DIR="$root/pipewire" PIPEWIRE_CONFIG_NAME=gameroom-client.conf \
  PIPEWIRE_MODULE_DIR="$check/empty" PIPEWIRE_CONFIG_PREFIX= \
  "$root/gameroom-local" --pipewire-smoke-test > "$check/missing-modules.out" 2> "$check/missing-modules.log"; then
  echo 'Missing PipeWire modules unexpectedly passed' >&2
  exit 1
fi

# Exercise extraction and the production child environment. Host overrides must
# not cause the bundled client to load incompatible system modules/config.
GAMEROOM_DATA="$check/profile" SPA_PLUGIN_DIR="$check/empty" \
  PIPEWIRE_CONFIG_DIR="$check/empty" PIPEWIRE_CONFIG_NAME=missing.conf \
  PIPEWIRE_MODULE_DIR="$check/empty" PIPEWIRE_CONFIG_PREFIX=missing \
  build/linux/gameroom --smoke-test
echo 'Bundled PipeWire configuration, native protocol, and video node export passed.'
