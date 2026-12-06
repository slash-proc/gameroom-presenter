# Presenter development

These instructions build and test the presenter from source. Running a packaged
application is covered in the [README](../README.md).

Run development commands from the repository root. Docker Compose supplies the
build toolchains and isolated test environments. The resulting Windows and
Linux applications run as native binaries without Docker or a developer
toolchain.

## Source

The repository includes the Rust GUI, Sunshine pairing/control code, native
Moonlight relay, vendored dependencies, and packaging scripts. Moonlight, ENet,
and nanors are under `third_party/`; no submodule checkout or sibling source
repository is required.

Rust owns the GUI, persisted profile, server connection, and capture lifecycle.
`src/connection.rs` binds the enrolled credentials and TLS settings to one
server origin for the worker. `native/` adapts Moonlight's C callbacks to the
media wire format across a subprocess boundary. The release executable starts a
second copy of itself in capture mode. `third_party/` holds upstream
sources and `scripts/` holds package and development commands.

The server owns the player and WASM processing core. The presenter follows its
[media protocol](https://github.com/slash-proc/gameroom-server/blob/main/PROTOCOL.md)
and [control API](https://github.com/slash-proc/gameroom-server/blob/main/server/README.md).
Dependency versions and provenance are recorded in [THIRD_PARTY.md](../THIRD_PARTY.md)
and `dependencies.json`.

## Linux build

```sh
docker compose --profile desktop run --build --rm linux-build
```

This compiles the native relay and Rust GUI, runs library and GUI state tests and the
configuration smoke check, and creates `build/Gameroom-Linux-x64.tar.gz`.

The package contains the standalone `gameroom` executable and license notices.

## Windows cross-build

```sh
docker compose --profile windows run --build --rm windows-build
```

This cross-compiles with MinGW and creates `build/Gameroom-Windows-x64.zip`,
containing the standalone `Gameroom.exe` and license notices.
OpenSSL source is pinned by version and SHA-256 in `dependencies.json`.

Compiler caches, downloads, packages, and test output stay under `build/`.
They are separate from the application's persistent user data.

## Smoke checks

The Linux builder runs `--smoke-test` automatically. It checks startup
configuration without opening a window. `--ui-smoke-test` opens the desktop UI,
renders ten frames, writes its result, and closes. Neither check captures a
Sunshine session.

For an automated Linux GUI screenshot after building the Linux package:

```sh
docker compose --profile desktop run --rm linux-preview
```

The `linux-preview` service runs a headless Xvfb check. It starts the app inside
the test container, saves `build/gui-preview/gameroom-linux.png`, and stops it.

For a best-effort Windows configuration check under Wine:

```sh
docker compose --profile windows run --build --rm windows-wine
```

Wine checks do not establish that pairing, capture, or rendering work on Windows.
Those require a real Windows machine.

## Release workflow

The [build and release workflow](../.github/workflows/release-client.yml)
builds both platforms on every push to `main` and every stable release tag
push. Builds on `main` upload artifacts to the workflow run. Only tag builds
publish a GitHub Release. Push `main` and wait for both builds to pass before
tagging that commit.

Release tags must use `vMAJOR.MINOR.PATCH`, without leading zeros, prerelease
suffixes, or build metadata. Presenter and server releases are independent.

Separate Linux runners build the Linux and Windows packages through Compose.
The builds need no Sunshine host, Discord token, or private credentials. CI
passes the tag version to Rust through `GAMEROOM_VERSION`. The version appears
in the binary, `--version` output, and its smoke-test result. Packages include
`VERSION.txt`. Local builds use the version in `Cargo.toml` unless explicitly
overridden; release builds do not rewrite manifests or lockfiles.

After both platforms build for a release tag, the workflow publishes these
GitHub Release assets:

- `Gameroom-vX.Y.Z-Linux-x64`
- `Gameroom-vX.Y.Z-Linux-x64.tar.gz`
- `Gameroom-vX.Y.Z-Windows-x64.exe`
- `Gameroom-vX.Y.Z-Windows-x64.zip`
- `SHA256SUMS`

Publishing uses `GITHUB_TOKEN` with contents-write permission on the publication
job. No repository-specific Actions secrets are required. Existing release
assets are not overwritten. The workflow does not sign Windows executables or
deploy servers.

## Capture integration check

`examples/relay-smoke.rs` exercises the presenter worker against an already
paired Sunshine host and a separately running server. Run from this repository
after building the Linux capture helper.

1. Put the existing Sunshine pairing files in `data/pairing/`.
2. Use the server's admin page to create a fresh one-use invitation. Save it as
   `build/smoke/enrollment-token` in a private directory. For a self-signed
   server, put its public certificate in `build/smoke/server-ca.pem`.
3. Use a disposable presenter profile through the existing Compose service:

```sh
SMOKE_HOST=your-sunshine-host docker compose --profile test run --rm native-smoke
```

`SMOKE_SERVER` defaults to `https://localhost:18443`. Set
`GAMEROOM_SMOKE_INPUT_DIR` to use a different input directory. The test writes
its results to `build/browser/`. To coordinate the quality-change and stop
checks with the server's `tests/browser-room.py`, set
`GAMEROOM_SMOKE_OUTPUT_DIR` to the server checkout's `build/browser/` directory.
The host runs the two existing Compose services separately.
