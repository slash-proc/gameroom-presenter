# Gameroom presenter

The [Gameroom presenter](https://github.com/slash-proc/gameroom-presenter) is a native Rust desktop relay for Windows and Linux. It captures a Sunshine stream through the bundled Moonlight client and sends compressed media to your Gameroom server over WSS. Friends watch in a browser; they cannot control the source computer. The packaged application is named Gameroom.

Extract the entire release archive, keep the bundled files together, and run `Gameroom.exe` on Windows or `./gameroom` on Linux. No Python, Rust installation, or Docker is needed on the source computer. The Linux package targets x86-64 desktops with glibc 2.36 or newer, X11/XWayland, OpenGL, and the XKB X11 library (`libxkbcommon-x11-0` on Debian/Ubuntu). The launcher loads the bundled OpenSSL libraries.

## First stream

1. Enter your server's HTTPS URL, a device name, and the server setup token under **Relay connection → Set up this device**. For a private/self-signed server, provide its trusted CA certificate in PEM format. Enroll the device, then connect.
2. Enter the Sunshine computer's address. Click **Pair with Sunshine**, then enter the displayed four-digit PIN in Sunshine's web interface. Pairing is remembered locally. Leave Application ID empty to select Desktop automatically.
3. Choose resolution, frame rate, bitrate, and codec. The initial settings are 3840 × 2160, 120 FPS, 60 Mbps, and AV1. The source encoder, display, network, and viewing browser must support the requested settings.
4. Click **Start stream**. When the stream is ready, copy its viewing link or open the player. Stopping the stream revokes that stream's viewing link.

Use **Apply changes** while live to restart capture with new quality settings while retaining the viewing link. Viewers may see a brief interruption. A saved preset records the complete source and quality configuration. **Save settings for the next stream** makes the current setup eligible for immediate startup through Discord.

## Discord

While connected, click **Link Discord account**, then run the displayed `/linkrelay` command in Discord. The one-use linking code expires after five minutes. Enable **Allow my linked Discord account to start streams** to allow `/stream` to control this relay. With saved settings or a named preset, the bot can start immediately; otherwise it asks for stream options. Only the linked Discord account can control this device.

Discord support is bundled in [Gameroom server](https://github.com/slash-proc/gameroom-server) and enabled with its `DISCORD_ENABLED` setting. Live Discord verification is a separate setup step.

## Local data and diagnostics

Configuration and pairing credentials live in `~/.config/gameroom` on Linux (or `$XDG_CONFIG_HOME/gameroom` when configured) and `%LOCALAPPDATA%\Gameroom` on Windows. `GAMEROOM_DATA` overrides that location. Existing Screenroom settings and pairing identities migrate automatically, so the rename does not require pairing again. Treat device tokens and pairing files as private. The setup token is used only for enrollment and is not saved by the GUI. A viewing link grants read-only access to its stream.

Expand **Activity & diagnostics** for connection and capture messages. `--smoke-test` validates startup configuration and writes `smoke-test.json` to the application data directory without opening a window. `--ui-smoke-test` opens the actual desktop UI, renders ten frames, writes `ui-smoke-test.json`, and closes. These checks do not validate Sunshine capture.

## Independent builds

This repository is the complete presenter project. It contains the Rust GUI,
Sunshine pairing/control code, native Moonlight relay, vendored upstream source,
and platform packaging. It builds without the server or bot source tree.
The server owns the player and WASM processing core; communication follows the
[versioned media protocol](https://github.com/slash-proc/gameroom-server/blob/main/PROTOCOL.md) and
[control API](https://github.com/slash-proc/gameroom-server/blob/main/server/README.md).

Moonlight, ENet, and nanors sources are vendored under `third_party/`. A fresh
clone does not need a submodule checkout or either other project to build.

Run the build tools from this directory:

```sh
docker compose --profile desktop run --build --rm linux-build
docker compose --profile windows run --build --rm windows-build
docker compose --profile desktop run --rm linux-preview
```

The archives are `build/Gameroom-Linux-x64.tar.gz` and
`build/Gameroom-Windows-x64.zip`. The actual Linux executable is
`build/linux/Gameroom`; `build/linux/gameroom` loads its bundled libraries and
starts it. These desktop applications run natively. Compose supplies the build
toolchains and isolated checks, and is not required on an end-user machine.

`docker compose --profile windows run --build --rm windows-wine` attempts a
best-effort Windows smoke test. An unsuccessful Wine run does not replace
testing on real Windows.

Compiler caches and generated test data remain under `build/`, separately from
the persistent application data described above. Existing caches were moved
into this project during the split, not duplicated.

## GitHub releases

The repository-root [release-client.yml](.github/workflows/release-client.yml) workflow runs on pushed stable tags
such as `v0.3.0`. Tags must use `vMAJOR.MINOR.PATCH`, with no leading zeros,
prerelease suffix, or build metadata. Presenter release tags build the native
applications only. The server has its own repository and release tags.

Separate Linux runners build Linux x86-64 and Windows x86-64 packages through
this project's Compose builders. The Windows build cross-compiles with MinGW;
CI does not validate capture or rendering on a real Windows computer. Linux
builds run library tests and the headless configuration smoke check. Builds
need no Sunshine host, Discord token, or private credentials.

CI stamps the tag's version into this disposable checkout's `Cargo.toml` and
the matching root package in `Cargo.lock`, leaving dependency pins intact.
The binary displays that version and includes it in `--smoke-test` output;
each package also contains `VERSION.txt`. Local builds retain the version in
the checked-in manifest. OpenSSL Windows source is pinned by version and
SHA256 in `dependencies.json` rather than resolving the newest release during
each build. Linux system libraries still receive the builder image's updates.

Only after both platforms build successfully, the workflow creates or updates
the GitHub Release with `Gameroom-vX.Y.Z-Linux-x64.tar.gz`,
`Gameroom-vX.Y.Z-Windows-x64.zip`, and `SHA256SUMS`. Uploading a tag is the release
action; the workflow neither deploys servers nor signs Windows executables.
Rerunning publication fails if assets already exist, protecting released files
from silent replacement. Configure Actions with permission to
write repository contents for the publication job. No personal token is needed.
The workflow builds directly from this repository's root; no sibling checkout
or repository-specific Actions secrets are required.

To check the release metadata helper locally:

```sh
docker compose --profile tools run --build --rm tooling python scripts/test-release-client.py
```

## Development integration

`examples/relay-smoke.rs` exercises the same worker as the GUI against a real
Sunshine host and a separately running server. It takes explicit runtime paths:

| Environment | Default | Purpose |
| --- | --- | --- |
| `SMOKE_SERVER` | `https://localhost:18443` | Server HTTPS origin |
| `SMOKE_HOST` | `10.2.3.4` | Paired Sunshine host |
| `GAMEROOM_SMOKE_OUTPUT` | `build/browser` | Shared browser-test output |
| `GAMEROOM_SMOKE_PAIRING` | `data/pairing` | Existing authorized pairing identity |
| `GAMEROOM_SMOKE_BOOTSTRAP` | `data/control/bootstrap.env` | Server setup-token file |
| `GAMEROOM_SMOKE_CA` | `data/tls/localhost.crt` | Trusted server certificate |

Set `GAMEROOM_DATA` to a disposable directory under `build/` when running that
example. It never uses the GUI's normal profile. Supply the pairing identity,
server setup token, and CA file through the paths above. The optional parent
workspace integration harness supplies them through mounts and coordinates the
browser check. No sibling source code is imported by the presenter.

The optional `legacy` Compose profile preserves the original Python development
sender under `legacy/`. It exists for the original local demo and regression
checks. The Rust desktop application is the supported native relay client.
