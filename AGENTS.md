# Project workflow

Use the simplest tool appropriate to the operation.

- Use the existing Docker Compose files for project builds, test environments,
  and running the server stack. Keep development toolchains in containers.
- Use direct Docker CLI commands for image and registry operations:
  `docker tag`, `docker push`, `docker pull`, `docker inspect`, and `docker login`.
  These do not require a Compose file.
- Do not create temporary Compose files or services just to wrap a Docker
  command, assign an image tag, or perform a registry operation. One-off tools
  may use `docker run --rm` when there is no suitable existing Compose service.
- Reuse an already-built, verified image when tagging and pushing it. Rebuild
  when its source or build inputs changed, not merely to assign another tag.
- Registry operations use the user's normal Docker login. The anonymous build
  configuration under `build/docker-config` is not a publishing credential.
- The desktop client runs as a native binary. Compose provides its build and
  test environment, not its end-user runtime.

Keep temporary files and build artifacts in the workspace, not `/tmp`. The
local server port is 18443.

## Presenter repository

This repository owns the native Rust presenter, bundled Moonlight capture
helper, and Linux/Windows packaging. The application and executable names remain
Gameroom; persistent user data remains in the existing Gameroom directories.

Run project commands from this repository's root. The release workflow builds
both native platforms on stable `vX.Y.Z` tags independently of the server
repository. Vendored Moonlight, ENet, and nanors sources are included in Git;
builds must not depend on sibling checkouts.

Do not restore the retired Python relay/demo or package a Python runtime with
the presenter. Keep build/release automation in the existing shell scripts and
standard tools. Do not add a scripting runtime just to set versions or copy files.

The main README is for users downloading and running the native application.
Keep build toolchains, Compose profiles, CI, and headless GUI checks in
`docs/DEVELOPMENT.md`. Never present `linux-preview`, Xvfb, or a container as
the normal way to launch the desktop app. Normal launch is `Gameroom.exe` on
Windows or the packaged `./gameroom` launcher on Linux.
