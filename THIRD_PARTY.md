Dependencies and provenance:

- `third_party/moonlight-common-c` is the official
  `moonlight-stream/moonlight-common-c` at revision
  `f007641bd148a0d2f3b611178f4f606facb9156b`, December 4, 2026. Its exact ENet
  (`dc2b340ad5014bdda041b331a118410569475e04`) and nanors
  (`5438d0e7a3740edd3986b3d844a0988113bfa228`) submodules and original licenses
  are retained as vendored source; no submodule checkout is required. The
  presenter does not install Sunshine.
- The native Rust GUI uses eframe/egui, Tokio, reqwest/native-tls,
  tokio-tungstenite, and OpenSSL. Resolved dependencies are pinned in
  `Cargo.lock`. The Windows build uses OpenSSL 3.5.10; the Linux package bundles
  Debian Bookworm's supported OpenSSL 3 libraries. OpenSSL and Moonlight license
  files are included in release packages.
- `legacy/` contains the original development sender and generated demo. Its
  Python packages are pinned in `legacy/requirements.txt`; the packaged desktop
  application has no Python or Docker runtime requirement.

`dependencies.json` records upstream revisions. To refresh Moonlight explicitly:

```sh
docker compose --profile tools run --build --rm tooling python scripts/update-dependencies.py
```

The update command changes only this presenter project. Server/player dependencies
are owned by the separate [gameroom-server](https://github.com/slash-proc/gameroom-server)
repository.
