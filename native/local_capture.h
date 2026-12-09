#pragma once
#include <atomic>
#include <chrono>
#include <cstdint>
#include <functional>
#include <memory>
#include <string>
#include <vector>

namespace local_capture {
using clock = std::chrono::steady_clock;
extern std::atomic<bool> stopped;
extern std::atomic<bool> keyframe;
extern std::string window_target;
extern bool source_picker;
extern bool exclude_discord_audio;
extern std::string selected_source_type;
extern std::string selected_source_title;
struct CaptureWindow { std::string id, title; };
struct WindowList { bool picker = false; std::vector<CaptureWindow> windows; };
WindowList list_windows();
struct Image {
  int width = 0, height = 0, stride = 0;
  std::vector<uint8_t> pixels; // BGRA, top to bottom
};
struct Display {
  virtual ~Display() = default;
  // False means no new image; throws on an unrecoverable error.
  virtual bool snapshot(Image &image) = 0;
  virtual std::string selected_type() const { return window_target.empty() ? "desktop" : "window"; }
  virtual std::string selected_title() const { return {}; }
};
std::unique_ptr<Display> open_display();
#ifdef __linux__
void smoke_test_pipewire();
bool portal_picker_available();
#endif
using AudioSink = std::function<void(const float *, size_t)>; // interleaved stereo, 48 kHz
void capture_audio(const AudioSink &sink);
struct Settings {
  int width, height, fps, bitrate;
  std::string codec;
};
using PacketSink = std::function<void(const uint8_t *, size_t, bool, int64_t)>;
class Encoder {
public:
  virtual ~Encoder() = default;
  virtual void encode(const Image &, int64_t pts, bool idr) = 0;
  virtual std::string codec() const = 0;
  virtual std::string name() const = 0;
};
std::unique_ptr<Encoder> open_encoder(const Settings &, PacketSink, bool software_only = false);
} // namespace local_capture
