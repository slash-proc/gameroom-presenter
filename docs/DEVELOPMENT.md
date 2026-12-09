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

Local capture is a second native helper, `gameroom-local`, built from the
Sunshine-derived adapters under `third_party/sunshine/` and `native/`.
It captures one display (X11 primary output, Wayland portal selection, or
Windows DXGI duplication) or one running window (XComposite, window-only portal
selection, or Windows Graphics Capture), encodes SDR video, and captures stereo system audio
(PulseAudio/PipeWire Pulse monitor or WASAPI loopback). NVENC and Linux VA-API
are probed at the requested codec; Windows also tries hardware Media Foundation.
Software H.264 is the final encoder candidate when H.264 is selected. Encoder
selection does not change the requested codec; HEVC/AV1 fail if no matching
hardware encoder can initialize. The publisher also rejects a helper codec
that differs from the requested one. The initial implementation uploads RAM
frames for hardware encoding; it does not yet retain GPU surfaces end to end.
Sunshine host services and GameStream over localhost are excluded.

The existing settings schema identifies local capture with
`host: "local://desktop"` or `host: "local://window/<target>"`. This survives normalization by existing servers,
including saved settings and Discord presets. Other host values keep their
existing remote Sunshine meaning, including `127.0.0.1`. New profiles select
local capture and H.264. No server update is required.

Window targets contain the platform, native handle, and process ID; they are
validated again when capture starts and on each frame. A closed or minimized
window stops capture without falling back to the desktop. Desktop and window
restore tokens are separate. The compositor must support window sources.
The helper's capability probe reports whether its backend has a native source
picker. This computer invokes it directly: Wayland requests monitor/window
sources together, while supported Windows versions use GraphicsCapturePicker.
Windows checks runtime activation and capture support, with enumeration as its
fallback. Remote Sunshine and backends without a picker use the same anchored,
scrolling menu. The selected remote application is a left-aligned dropdown;
there is no wrapper modal, search field, or separate Choose button.
New profiles default to the local desktop. Native selection starts
`--prepare-source` immediately with a fresh system picker.
The worker retains that child and the exact portal session. Its bounded JSON
selection response contains no media; it waits for `start width height fps kbps
codec` on stdin before initializing an encoder or audio. The publisher consumes
that prepared child rather than opening a second chooser. The selection response
identifies desktop/window (Wayland) or an opaque item and title (Windows), so a
prepared display also follows the desktop settings path. New window/item streams
require a prepared selection. A live Wayland quality restart may use its restore
token; Windows asks its picker again. Cancel/source changes discard the pending
or prepared child. The explicit `--prepare-window <target>` mode also exercises
this protocol in the isolated X11 media check.
Windows capture uses a free-threaded WinRT frame pool with D3D11 readback;
`native/windows_wgc.h` supplies ABI declarations missing from MinGW's headers.
Application audio remains system loopback on all platforms.

Remote Sunshine application lists come from the paired host's authenticated
`/applist` endpoint with its saved certificate pin. Configured titles map to
their launch IDs; an empty ID resolves the Desktop entry by name and reports
an error when it is absent. Lists are scoped to the current host and refreshed
after pairing or on request. The GameStream API exposes configured launch
entries, not a remote enumeration of running windows.

The helper writes one bounded JSON line reporting the selected codec/encoder,
then the same `GSW1` binary media records as the Moonlight helper. The publisher
waits for the handshake before describing the source and for a video packet
before acknowledging startup. `keyframe` and `stop` lines on stdin control
both helpers. Closing stdin stops capture. Pipe sizes and publication timeouts
bound buffering; the parent kills an unresponsive helper during teardown.

`scripts/build-capture-deps.sh` downloads SHA-256-pinned FFmpeg, x264, Opus,
and NVIDIA headers and builds only the required native libraries in Compose.
`scripts/bundle-local-capture.sh` prepares a manifest of the helper and its
Linux runtime libraries. `build.rs` embeds that bundle in the standalone
presenter. Runtime extraction verifies content hashes and uses a versioned
directory under Gameroom's saved data. No developer toolchain or separate
Sunshine installation is required on the user's machine.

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

## Application icons

`images/icon.webp` is the original artwork. The committed `icon.png` supplies
the native window/taskbar icon and Linux application-menu icon; `icon.ico`
supplies the Windows executable icon at sizes from 16 to 256 pixels. After
updating the artwork, regenerate both with the existing container tools:

```sh
docker compose --profile desktop run --rm --no-deps linux-build bash scripts/update-icons.sh
```

The Windows build embeds the ICO using the MinGW resource compiler. On Linux,
GUI startup registers the embedded PNG and `gameroom.desktop` under
`XDG_DATA_HOME` (normally `~/.local/share`) before creating its window. The
desktop ID and app ID are `gameroom`; `StartupWMClass` matches the actual
invocation's filename for X11/XWayland, including version-named standalone
downloads. Managed entries update after moving or renaming the executable;
existing custom entries are preserved. `--install-desktop-entry` explicitly
replaces the entry without opening the GUI. The archive includes a wrapper
script and the PNG. Icon-registration failures appear in Diagnostics and do
not prevent startup; smoke/version/capture modes do not register anything.

Compiler caches, downloads, packages, and test output stay under `build/`.
They are separate from the application's persistent user data.

## Attendee snapshots

The presenter accepts `{"type":"viewers","room_id":"…","viewers":["Alice","Bob"]}`
over its existing authenticated control connection. Each message replaces the
list for the active room; duplicate names remain separate viewer connections.
The count is the list length. A missing snapshot means unknown, while `[]`
means zero viewers. Older servers continue to work without attendee information.

Room state precedes the initial snapshot and establishes the active room ID.
The presenter ignores snapshots for other rooms, clears the list on stop/error
or disconnect, and retains it during capture restarts in the same room. Reconnects
require a fresh snapshot. Attendee state and the drawer toggle are not persisted.
GUI state tests cover those transitions and the right-side drawer's placement
without requesting native window resize commands.

Discord-managed presenter names use additive `name` and `name_locked` fields
on enrollment and the initial control response. A later
`{"type":"presenter_name","name":"username","name_locked":true}` update
supports an already-linked presenter's Discord start. The worker applies the
verified enrollment identity before connecting, and the GUI disables the Name
editor while the server marks it managed. Capture configuration events retain
the authoritative name. The lock is session state and clears on disconnect;
ordinary enrollments and older servers keep the existing local Name behavior.

The initial control `connected` response advertises `discord_enabled: true`
when the server runs its Discord integration. Only then does the presenter
request announcement channels and show the two selectors beneath Server on
Stream. An explicit false hides those controls. Older servers without this
field use the connected response's Discord-managed identity (`name_locked`)
as a fallback. Disconnecting or switching servers clears this capability and
the channel list.

Each saved backend pairing stores only its last Discord guild/channel choice,
including a guild with channel None. Per-guild channel history is scoped to the
backend and kept in GUI memory only. Restore validates current guild/channel
eligibility, applies the choice through the normal server action when needed,
and persists confirmed changes. Failed changes retain the previous selection.

The ignored `server_viewer_transcript_replays_in_the_attendee_drawer` and
`server_identity_transcript_fills_and_locks_the_name` tests replay sanitized
server integration evidence through the real GUI event handling. Supply the
JSON paths through `GAMEROOM_VIEWER_TRANSCRIPT` and
`GAMEROOM_IDENTITY_TRANSCRIPT` inside the build container and run the selected
test with `-- --ignored`. These fixtures are test artifacts, not build inputs.

## Smoke checks

Presenter pairing uses ML-DSA-87 CSRs and server-issued certificates. Both native
platforms statically link the verified OpenSSL 3.5.10 source pinned in
`dependencies.json`. The Linux build initializes it with
`scripts/build-openssl-linux.sh`; run the normal Compose build before direct
Cargo commands so the private OpenSSL prefix exists. Development images select
that prefix rather than the distribution's older OpenSSL.

The v2 control exchange uploads no capture source, encoder settings, or presets.
Start and reconfigure requests retain their settings locally and accept only a
matching request/room response. Each control and ingest connection obtains a new
challenge, signs its exact decoded bytes, exchanges the proof for a single-use
route-bound upgrade grant, and validates HTTPS with the selected server's trust
configuration. Revoked/expired pairing failures stop automatic reconnect.
Saved profiles bind credentials and trusted CA paths to individual HTTPS origins.

`examples/pairing-smoke.rs` exercises the real worker against an isolated server
fixture. Mount that fixture read-only with the existing `native-smoke` service;
set `GAMEROOM_PAIRING_FIXTURE=/smoke-input` and use a disposable `GAMEROOM_DATA`.
It checks enrollment, control authentication, channel preselection, saving None,
saving a channel, credential persistence and reconnect. With
`GAMEROOM_PAIRING_REUSE=1` it uses the saved fixture identity; with
`GAMEROOM_PAIRING_PUBLISH=1` it also starts, reconfigures and stops a local
H.264 stream. Run that mode under a disposable Xvfb desktop, never a user's
session. The fixture's external Discord API must be mocked. These checks do not
establish hybrid post-quantum TLS negotiation on every operating system or proxy.

The Linux builder runs `--smoke-test` automatically. It checks startup
configuration and the bundled PipeWire client runtime without opening a window
or capturing a desktop. The PipeWire check creates a context, opens a local
socket pair, and exports a video node, exercising the native protocol and
client-node modules. `--ui-smoke-test` opens the desktop UI,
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
`VERSION.txt`. Release builds do not rewrite manifests or lockfiles.

Local builds use the highest stable tag reachable from the checkout, increment
its patch number, and add an alpha build number plus the short source SHA:
after `v0.2.3`, the first build is `0.2.4-alpha1+abcdef0`. Uncommitted tracked
or untracked source changes add `.dirty`. The shared Linux/Windows counter is
stored under `build/local-version/` and increments for each package build,
including simultaneous builds. A new base version starts a new counter.
Direct Cargo builds use the same resolver when Cargo recompiles the package.

`GAMEROOM_VERSION` overrides the entire version, as it does for release tags.
`GAMEROOM_BUILD_NUMBER` can supply the alpha build number without advancing the
local counter; main-branch CI uses its workflow run number for both platforms.
Builds need fetched stable tags, or an explicit version override. Check the
resolver in the existing tooling container with
`docker compose --profile tools run --rm tooling bash scripts/test-build-version.sh`.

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

## Local capture integration check

After a Linux build, run:

```sh
docker compose --profile desktop run --rm linux-build bash scripts/test-local-capture.sh
```

This creates an isolated Xvfb desktop and PulseAudio test sink inside the build
container. It captures three desktop sessions and three window sessions at two resolutions, requests fresh IDRs,
checks media timestamps and sequence numbers, verifies clean shutdown, decodes
the video with the system FFmpeg test tool, and decodes actual Opus packets to
confirm non-silent stereo audio. The window fixture is completely covered by
another window, so changing decoded frames establish capture independent of
desktop occlusion. Window sessions also use the prepare/start protocol and check
that no media appears before the start command. A closed-window check rejects the old target without
producing a stream. A local TLS WebSocket ingest fixture exercises
the Rust publisher and viewer-join keyframe forwarding. It uses no real desktop,
pairing, server token, or external server. Results stay in
`build/local-capture-smoke/` and `build/local-window-smoke/`.

PipeWire's configuration and native/client-node modules are bundled alongside
its shared library and SPA support plugin. The helper uses private
`PIPEWIRE_CONFIG_DIR`, `PIPEWIRE_MODULE_DIR`, and `SPA_PLUGIN_DIR` paths so its
library does not load a different version of the desktop's client modules.
The child preloads the host's matching libva/libva-drm/libdrm group when present,
so the bundled older VA-API loader cannot override the installed graphics
driver's ABI. The bundled graphics libraries remain a fallback on systems
without that host group. Only the child environment changes.
This client still connects to the desktop's portal-authorized PipeWire remote.
To check the packaged runtime in a container without PipeWire installed:

```sh
docker compose --profile tools run --rm tooling bash scripts/test-pipewire-runtime.sh
```

This also reproduces failure with missing configuration/modules and checks
that the standalone presenter overrides incompatible inherited search paths.

Wayland portal behavior, Windows desktop/window capture and hardware encoders require
desktop/driver checks on their target systems. Wine configuration checks do not
validate DXGI or WASAPI. Audio capture retries on device disconnection while video
continues. Selecting a different default output during a live session may require
restarting capture on PulseAudio desktops.

For a synthetic encoder check without a desktop, audio, or server connection,
build the `encoder-probe` example in the Linux Compose service with the same
`GAMEROOM_LOCAL_CAPTURE_DIR` and `GAMEROOM_CAPTURE_BUILD` values as the Linux
build script. Run its native binary on the target machine:

```sh
GAMEROOM_DATA="$PWD/build/encoder-probe-profile" \
  build/linux-target/debug/examples/encoder-probe 1920 1200 120 30000 hevc \
  build/encoder-probe.hevc
```

This uses the production helper extraction and child environment, encodes 120
synthetic frames, requests two keyframes, and reports the actual codec/encoder,
dimensions, frame rate, bitrate, and elapsed encoding time. The final elementary
video output path is optional. The isolated desktop integration check asserts
that unavailable HEVC/AV1 fail without substituting H.264.

## Planned: Dynamic NVENC SDK Support

`third_party/sunshine/encoder.cpp` currently uses FFmpeg's `*_nvenc` encoders
compiled against a single `nv-codec-headers` version (`n12.1.14.0` in
`scripts/build-capture-deps.sh`). Because FFmpeg bakes `NVENCAPI_VERSION` and
`NV_ENC_*_VER` struct version macros at compile time, older NVIDIA drivers
(e.g., drivers exposing NVENC API 8.x) fail with an NVENC version mismatch, and
HEVC has no software fallback when `hevc_mf` is also unavailable.

**Planned improvement:** Port Sunshine's dynamic NVENC factory approach
(`build/local-capture-research/src/nvenc/nvenc_dynamic_factory_versions.h` and
`nvenc_dynamic_factory*.cpp`), which compiles separate NVENC D3D11/CUDA backends
for multiple SDK versions (e.g., `11.0`, `12.0`, `13.0`, plus older SDKs if
needed for legacy drivers) and selects the highest version supported by the
installed driver at runtime via `NvEncodeAPIGetMaxSupportedVersion`.
