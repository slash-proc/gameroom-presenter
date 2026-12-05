#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p build/tmp
export TMPDIR="$PWD/build/tmp"

repository=moonlight-stream/moonlight-common-c
checkout=build/upstream-moonlight
if [ ! -d "$checkout/.git" ]; then
  git clone --no-checkout "https://github.com/$repository.git" "$checkout"
fi
git -C "$checkout" fetch origin master
revision=$(git -C "$checkout" rev-parse FETCH_HEAD)
git -C "$checkout" checkout --detach "$revision"
git -C "$checkout" submodule update --init --recursive
revision_date=$(git -C "$checkout" show -s --format=%cI "$revision")

work=$(mktemp -d "$TMPDIR/moonlight.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/source"
tar --exclude=.git --exclude=.github -C "$checkout" -cf - . | tar -xf - -C "$work/source"
printf '%s\n' "$revision" > "$work/source/UPSTREAM_REVISION"
jq --arg repository "$repository" --arg revision "$revision" --arg date "$revision_date" \
  '.moonlight = {repository: $repository, revision: $revision, date: $date}' \
  dependencies.json > "$work/dependencies.json"

rm -rf third_party/moonlight-common-c
mv "$work/source" third_party/moonlight-common-c
mv "$work/dependencies.json" dependencies.json
printf 'Moonlight revision: %s\n' "$revision"
