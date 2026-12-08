#!/usr/bin/env bash
set -euo pipefail
cd /workspace
resolver="$PWD/scripts/build-version.sh"
mkdir -p build/version-tests
test_root=$(mktemp -d "$PWD/build/version-tests/check.XXXXXX")
trap 'rm -rf -- "$test_root"' EXIT
unset GAMEROOM_VERSION GAMEROOM_BUILD_NUMBER
mkdir "$test_root/repository"
cd "$test_root/repository"
git init -q -b main
git config user.name 'Version test'
git config user.email 'version-test@example.invalid'
printf 'build/\n' > .gitignore
git add .gitignore
git commit -qm 'Version fixture'
git tag v0.2.3
git tag v0.2.99-alpha9
sha=$(git rev-parse --short=7 HEAD)
version() { bash "$resolver"; }
test "$(version)" = "0.2.4-alpha1+$sha"
test "$(version)" = "0.2.4-alpha2+$sha"
GAMEROOM_VERSION=0.2.3 bash "$resolver" > "$test_root/release"
test "$(cat "$test_root/release")" = 0.2.3
GAMEROOM_BUILD_NUMBER=42 bash "$resolver" > "$test_root/ci"
test "$(cat "$test_root/ci")" = "0.2.4-alpha42+$sha"
# Explicit versions and CI numbers do not consume the local counter.
test "$(version)" = "0.2.4-alpha3+$sha"
printf 'uncommitted source\n' > source.rs
test "$(version)" = "0.2.4-alpha4+$sha.dirty"
git add source.rs
test "$(version)" = "0.2.4-alpha5+$sha.dirty"
git commit -qm 'Changed source'
sha=$(git rev-parse --short=7 HEAD)
test "$(version)" = "0.2.4-alpha6+$sha"
# A stable tag on another branch must not change this checkout's version.
git checkout -qb other
git commit -qm 'Other branch' --allow-empty
git tag v9.0.0
git checkout -q main
test "$(version)" = "0.2.4-alpha7+$sha"
# Parallel native builds must each receive a distinct build number.
version > "$test_root/parallel-a" &
first=$!
version > "$test_root/parallel-b" &
second=$!
wait "$first"
wait "$second"
printf '0.2.4-alpha8+%s\n0.2.4-alpha9+%s\n' "$sha" "$sha" > "$test_root/expected"
sort "$test_root/parallel-a" "$test_root/parallel-b" > "$test_root/actual"
cmp "$test_root/expected" "$test_root/actual"
git tag v0.2.4
test "$(version)" = "0.2.5-alpha1+$sha"
printf 'invalid\n' > build/local-version/0.2.5.counter
if version > "$test_root/invalid.out" 2> "$test_root/invalid.err"; then
  echo 'Invalid counter was accepted' >&2
  exit 1
fi
grep -q 'Invalid local build counter' "$test_root/invalid.err"
if GAMEROOM_BUILD_NUMBER=invalid version > "$test_root/invalid-ci.out" 2> "$test_root/invalid-ci.err"; then
  echo 'Invalid CI build number was accepted' >&2
  exit 1
fi
git tag v0.3.0
test "$(version)" = "0.3.1-alpha1+$sha"
mkdir "$test_root/no-repository"
cd "$test_root/no-repository"
test "$(GAMEROOM_VERSION=0.2.3 bash "$resolver")" = 0.2.3
if GIT_CEILING_DIRECTORIES="$test_root" version > "$test_root/no-tag.out" 2> "$test_root/no-tag.err"; then
  echo 'A build without release tags was accepted' >&2
  exit 1
fi
grep -q 'No reachable stable release tag' "$test_root/no-tag.err"
echo 'Local alpha versions, source identity, dirty state, counters, concurrent builds, CI and release overrides passed.'
