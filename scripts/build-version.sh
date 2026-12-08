#!/usr/bin/env bash
# Run from the repository root. Explicit release versions never consume a local build number.
set -euo pipefail
if [ -n "${GAMEROOM_VERSION:-}" ]; then
  printf '%s\n' "$GAMEROOM_VERSION"
  exit 0
fi

git_cmd=(git -c "safe.directory=$PWD")
base=
while IFS= read -r tag; do
  if [[ "$tag" =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
    base="${BASH_REMATCH[1]}.${BASH_REMATCH[2]}.$((BASH_REMATCH[3] + 1))"
    break
  fi
done < <("${git_cmd[@]}" tag --merged HEAD --sort=-version:refname)
if [ -z "$base" ]; then
  echo 'No reachable stable release tag. Fetch release tags and history, or set GAMEROOM_VERSION explicitly.' >&2
  exit 1
fi
sha=$("${git_cmd[@]}" rev-parse --short=7 HEAD)
metadata="$sha"
source_state=$("${git_cmd[@]}" status --porcelain --untracked-files=normal)
if [ -n "$source_state" ]; then
  metadata+=.dirty
fi

number=${GAMEROOM_BUILD_NUMBER:-}
if [ -z "$number" ]; then
  mkdir -p build/local-version
  # Linux and Windows builds share this counter, including concurrent builds.
  exec 9>build/local-version/lock
  flock -x 9
  counter="build/local-version/$base.counter"
  previous=0
  if [ -f "$counter" ]; then
    read -r previous < "$counter"
  fi
  if [[ ! "$previous" =~ ^(0|[1-9][0-9]*)$ ]] || [ "${#previous}" -gt 15 ]; then
    echo "Invalid local build counter: $counter" >&2
    exit 1
  fi
  number=$((previous + 1))
  printf '%s\n' "$number" > "$counter.new"
  mv "$counter.new" "$counter"
fi
if [[ ! "$number" =~ ^[1-9][0-9]*$ ]]; then
  echo 'GAMEROOM_BUILD_NUMBER must be a positive integer.' >&2
  exit 1
fi
printf '%s-alpha%s+%s\n' "$base" "$number" "$metadata"
