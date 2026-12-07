Dependencies and provenance:

- `third_party/moonlight-common-c` is the official
  `moonlight-stream/moonlight-common-c` at revision
  `f007641bd148a0d2f3b611178f4f606facb9156b`, December 4, 2026. Its exact ENet
  (`dc2b340ad5014bdda041b331a118410569475e04`) and nanors
  (`5438d0e7a3740edd3986b3d844a0988113bfa228`) submodules and original licenses
  are retained as vendored source; no submodule checkout is required. The
  presenter does not install Sunshine.
- `third_party/sunshine` contains a maintained capture/encoding extraction from
  LizardByte/Sunshine `v2026.914.233613`, licensed GPL-3.0-or-later. Its
  [extraction notes](third_party/sunshine/README.md) identify upstream files,
  source archive checksum, and adaptations. Sunshine's host services, web UI,
  discovery, pairing server, input drivers and UPnP are excluded.
- Native local capture statically links FFmpeg 7.1.3, x264
  `0.164.3095+gitbaee400`, and Opus 1.5.2. NVIDIA encoder headers are pinned to
  `n12.1.14.0`. Source archive URLs and SHA-256 checksums are in
  `scripts/build-capture-deps.sh`; the build does not use a system ffmpeg CLI.
  Linux additionally bundles the capture helper's desktop shared libraries and
  their distribution copyright notices. Platform drivers and desktop services
  are supplied by the operating system. Windows uses system DXGI, D3D11,
  Media Foundation and WASAPI, and includes no additional audio/input driver.
- The native Rust GUI uses eframe/egui, Tokio, reqwest/native-tls,
  tokio-tungstenite, and OpenSSL. Resolved dependencies are pinned in
  `Cargo.lock`. The Windows build uses OpenSSL 3.5.10; the Linux package bundles
  Debian Bookworm's supported OpenSSL 3 libraries. OpenSSL and Moonlight license
  files are included in release packages alongside Sunshine, FFmpeg, x264,
  Opus and NVIDIA header notices.

`dependencies.json` records upstream revisions. To refresh Moonlight explicitly:

```sh
docker compose --profile tools run --build --rm tooling bash scripts/update-moonlight.sh
```

The update command changes only this presenter project. Server/player dependencies
are owned by the separate [gameroom-server](https://github.com/slash-proc/gameroom-server)
repository.
