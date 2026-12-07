# Sunshine capture extraction

These GPL-3.0-or-later files are adapted from LizardByte/Sunshine
`v2026.914.233613` (September 15, 2026):

https://github.com/LizardByte/Sunshine/tree/v2026.914.233613

Upstream source archive SHA-256:
`8daf9d5d77b04e501132a0a5529d40f36431a5925f4a3ba2fb30d5984f31eebd`.

- `capture_linux.cpp`: `src/platform/linux/x11grab.cpp` and `audio.cpp`:
  display acquisition, cursor blending, and PulseAudio monitor capture.
- `capture_windows.cpp`: `src/platform/windows/display_base.cpp`,
  `display_ram.cpp`, and `audio.cpp`: DXGI duplication, staging readback,
  desktop reinitialization, and WASAPI loopback capture.
- `encoder.cpp`: `src/video.cpp`: hardware/software encoder selection,
  SDR colorspace, low-delay settings, and requested IDR frames.

Changes for Gameroom: replace Sunshine's shared mailboxes, host configuration,
logging and display/input management with `native/local_capture.h`; use a
single SDR source, stereo audio, and FFmpeg's encoder API. Frames are uploaded
from RAM for hardware encoding. GameStream servers, pairing, application
launching, input injection, driver installation, web UI, discovery, and UPnP
are excluded. Linux Wayland portal/PipeWire support lives in
`native/portal_capture.cpp` and uses compositor consent. Gameroom adds running
window enumeration and capture through XComposite, the Wayland window portal,
and Windows Graphics Capture; these additions are not Sunshine application
launch entries. The minimal WinRT ABI declarations are in `native/windows_wgc.h`.

This is a maintained extraction, not an upstream-supported Sunshine library.
The upstream copyright and GPL license are retained in `LICENSE`.
