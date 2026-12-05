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

The server owns the player and WASM processing core. The presenter follows its
[media protocol](https://github.com/slash-proc/gameroom-server/blob/main/PROTOCOL.md)
and [control API](https://github.com/slash-proc/gameroom-server/blob/main/server/README.md).
Dependency versions and provenance are recorded in [THIRD_PARTY.md](../THIRD_PARTY.md)
and `dependencies.json`.

## Linux build

```sh
docker compose --profile desktop run --build --rm linux-build
```

This compiles the native relay and Rust GUI, runs library tests and the
configuration smoke check, and creates `build/Gameroom-Linux-x64.tar.gz`.

The package contains `Gameroom`, the `gameroom` launcher, the native capture
helper, and bundled libraries. The launcher loads the bundled OpenSSL libraries.

## Windows cross-build

```sh
docker compose --profile windows run --build --rm windows-build
```

This cross-compiles with MinGW and creates `build/Gameroom-Windows-x64.zip`,
containing `Gameroom.exe`, the native capture helper, DLLs, and licenses.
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

The [release workflow](../.github/workflows/release-client.yml) runs on pushed
stable tags such as `v0.3.0`. Tags must use `vMAJOR.MINOR.PATCH`, without leading
zeros, prerelease suffixes, or build metadata. Presenter and server releases
are independent.

Separate Linux runners build the Linux and Windows packages through Compose.
The builds need no Sunshine host, Discord token, or private credentials. CI
stamps the release version into the disposable checkout's `Cargo.toml` and the
matching root package in `Cargo.lock`, leaving dependency pins intact. The
version appears in the binary and its smoke-test result. CI packages also
contain `VERSION.txt`; local builds retain the checked-in manifest version.

After both platforms build, the workflow uploads these GitHub Release assets:

- `Gameroom-vX.Y.Z-Linux-x64.tar.gz`
- `Gameroom-vX.Y.Z-Windows-x64.zip`
- `SHA256SUMS`

Publishing uses `GITHUB_TOKEN` with contents-write permission on the publication
job. No repository-specific Actions secrets are required. Existing release
assets are not overwritten. The workflow does not sign Windows executables or
deploy servers.

Check release-version preparation locally with:

```sh
docker compose --profile tools run --build --rm tooling python scripts/test-release-client.py
```

## Capture integration check

`examples/relay-smoke.rs` exercises the GUI's worker against an already paired
Sunshine host and a separately running server. It takes explicit runtime paths:

| Environment | Default | Purpose |
| --- | --- | --- |
| `SMOKE_SERVER` | `https://localhost:18443` | Server HTTPS origin |
| `SMOKE_HOST` | `10.2.3.4` | Paired Sunshine host |
| `GAMEROOM_SMOKE_OUTPUT` | `build/browser` | Shared browser-test output |
| `GAMEROOM_SMOKE_PAIRING` | `data/pairing` | Existing pairing identity |
| `GAMEROOM_SMOKE_BOOTSTRAP` | `data/control/bootstrap.env` | Server setup-token file |
| `GAMEROOM_SMOKE_CA` | `data/tls/localhost.crt` | Trusted server certificate |

Set `GAMEROOM_DATA` to a disposable directory under `build/` when running the
example. It does not use the GUI's normal profile. Supply the pairing identity,
setup token, and CA file through the paths above. The optional parent workspace
integration harness supplies these mounts and coordinates the browser check.

The `legacy` Compose profile retains the original Python development sender
for the local demo and regression checks. It is not used by the native presenter.
