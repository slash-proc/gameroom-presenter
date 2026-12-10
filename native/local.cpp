#include "local_capture.h"
#include <array>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <stdexcept>
#include <thread>
#include <sstream>
#include <opus/opus_multistream.h>
#ifdef _WIN32
#include <windows.h>
#include <io.h>
#include <fcntl.h>
#else
#include <cerrno>
#include <csignal>
#include <unistd.h>
#endif

namespace local_capture {
std::atomic<bool> stopped{false}, keyframe{true};
std::string window_target;
bool source_picker = false;
bool exclude_discord_audio = false;
std::string selected_source_type;
std::string selected_source_title;
}
using namespace local_capture;
namespace {
clock::time_point epoch;
std::mutex output_mutex;
uint32_t sequence = 0;
unsigned video_codec = 1;
uint64_t elapsed_us() {
  return std::chrono::duration_cast<std::chrono::microseconds>(clock::now() - epoch).count();
}
void write_bytes(const uint8_t *bytes, size_t length) {
  while (length && !stopped) {
#ifdef _WIN32
    int count = _write(_fileno(stdout), bytes, unsigned(length));
#else
    ssize_t count = write(STDOUT_FILENO, bytes, length);
#endif
    if (count < 0 && errno == EINTR) continue;
    if (count <= 0) { stopped = true; break; }
    bytes += count; length -= size_t(count);
  }
}
void record(unsigned type, const uint8_t *data, size_t length, bool idr, uint64_t pts, uint32_t duration) {
  if (!length || length > 4 * 1024 * 1024) throw std::runtime_error("Invalid encoded packet size");
  std::lock_guard lock(output_mutex);
  uint8_t header[32]{};
  memcpy(header, "GSW1", 4);
  header[4] = 1; header[5] = uint8_t(type); header[6] = idr;
  header[7] = type == 1 ? uint8_t(video_codec) : 0;
  auto le32 = [&](int offset, uint32_t value) {
    for (int index = 0; index < 4; ++index) header[offset + index] = uint8_t(value >> (index * 8));
  };
  le32(8, sequence++); le32(12, uint32_t(length));
  le32(16, uint32_t(pts)); le32(20, uint32_t(pts >> 32)); le32(24, duration);
  write_bytes(header, sizeof(header)); write_bytes(data, length);
}
void control() {
  char line[64];
  size_t used = 0;
  for (;;) {
    char byte;
#ifdef _WIN32
    int count = _read(_fileno(stdin), &byte, 1);
#else
    ssize_t count = read(STDIN_FILENO, &byte, 1);
#endif
    if (count < 0 && errno == EINTR) continue;
    if (count <= 0) break;
    if (byte != '\n') { if (used < sizeof(line) - 1) line[used++] = byte; continue; }
    line[used] = 0;
    if (strcmp(line, "stop") == 0) break;
    if (strcmp(line, "keyframe") == 0) keyframe = true;
    used = 0;
  }
  stopped = true;
}
void audio_session() {
  // The process boundary also bounds shutdown if a system audio API blocks.
  // Every thread owns its encoder; the parent can terminate the whole helper.
    int error;
    const unsigned char mapping[]{0, 1};
    auto *encoder = opus_multistream_encoder_create(48000, 2, 1, 1, mapping, OPUS_APPLICATION_RESTRICTED_LOWDELAY, &error);
    if (!encoder || error != OPUS_OK) throw std::runtime_error("Cannot initialize stereo Opus encoder");
    std::unique_ptr<OpusMSEncoder, decltype(&opus_multistream_encoder_destroy)> owner(encoder, opus_multistream_encoder_destroy);
    opus_multistream_encoder_ctl(encoder, OPUS_SET_BITRATE(128000));
    std::vector<float> pending;
    std::array<unsigned char, 4096> packet{};
    uint64_t pts = 0;
    bool announced = false;
    capture_audio([&](const float *samples, size_t count) {
      if (!announced) {
        fprintf(stderr, "Local capture audio: ready\n");
        announced = true;
      }
      pending.insert(pending.end(), samples, samples + count);
      size_t consumed = 0;
      while (pending.size() - consumed >= 960 && !stopped) {
        int length = opus_multistream_encode_float(encoder, pending.data() + consumed, 480, packet.data(), packet.size());
        if (length < 0) throw std::runtime_error("Cannot encode system audio");
        uint64_t current = elapsed_us();
        if (!pts || current > pts + 100000 || pts > current + 100000) pts = current > 10000 ? current - 10000 : 0;
        record(2, packet.data(), size_t(length), false, pts, 10000);
        pts += 10000;
        consumed += 960;
      }
      pending.erase(pending.begin(), pending.begin() + consumed);
    });
}
void audio() {
  while (!stopped) {
    try { audio_session(); }
    catch (const std::exception &error) {
      fprintf(stderr, "Local capture audio: %s. Retrying while video continues.\n", error.what());
    }
    for (int attempt = 0; attempt < 20 && !stopped; ++attempt)
      std::this_thread::sleep_for(std::chrono::milliseconds(100));
  }
}
int number(const char *text, int low, int high) {
  char *end = nullptr;
  long value = strtol(text, &end, 10);
  if (!*text || *end || value < low || value > high) throw std::runtime_error("Invalid local capture settings");
  return int(value);
}
std::string json_string(const std::string &value) {
  std::string output = "\"";
  for (unsigned char c : value) {
    if (c == '"' || c == '\\') { output += '\\'; output += char(c); }
    else if (c < 32) { char escaped[7]; snprintf(escaped, sizeof(escaped), "\\u%04x", c); output += escaped; }
    else output += char(c);
  }
  return output + "\"";
}
} // namespace

#ifdef GAMEROOM_EMBEDDED_MAIN
extern "C" int gameroom_local_capture_main(int argc, char **argv);
int gameroom_local_capture_main(int argc, char **argv) {
#else
int main(int argc, char **argv) {
#endif
#ifdef _WIN32
  _setmode(_fileno(stdout), _O_BINARY);
#else
  signal(SIGPIPE, SIG_IGN);
#endif
  if (argc == 2 && strcmp(argv[1], "--probe") == 0) {
    puts("{\"protocol\":1,\"video\":\"sunshine-derived\",\"audio\":\"opus-stereo-48000\"}");
    return 0;
  }
#ifdef __linux__
  if (argc == 2 && strcmp(argv[1], "--pipewire-smoke-test") == 0) {
    try {
      smoke_test_pipewire();
      puts("{\"protocol\":1,\"pipewire\":\"ready\"}");
      return 0;
    } catch (const std::exception &error) {
      fprintf(stderr, "Local capture: %s\n", error.what());
      return 1;
    }
  }
#endif
  int result = 0;
  try {
    if (argc == 2 && strcmp(argv[1], "--list-windows") == 0) {
      auto list = list_windows();
      printf("{\"picker\":%s,\"windows\":[", list.picker ? "true" : "false");
      bool first = true;
      for (const auto &window : list.windows) {
        printf("%s{\"id\":%s,\"title\":%s}", first ? "" : ",", json_string(window.id).c_str(), json_string(window.title).c_str());
        first = false;
      }
      puts("]}");
      return 0;
    }
    source_picker = argc == 2 && strcmp(argv[1], "--prepare-source") == 0;
    bool probe_encoder = (argc == 7 || argc == 8) && strcmp(argv[1], "--probe-encoder") == 0;
    bool prepared = source_picker || (argc == 3 && strcmp(argv[1], "--prepare-window") == 0);
    std::unique_ptr<Display> display;
    std::array<std::string, 5> values;
    if (prepared) {
      window_target = source_picker ? "picker" : argv[2];
      if (window_target.empty()) throw std::runtime_error("Choose an application window");
      display = open_display();
      // Retain this exact portal session. No encoder, audio capture, or media
      // output starts until the presenter explicitly sends the start command.
      printf("{\"protocol\":1,\"selected\":%s,\"title\":%s}\n", json_string(display->selected_type()).c_str(), json_string(display->selected_title()).c_str());
      fflush(stdout);
      std::string line;
      for (;;) {
        char byte;
#ifdef _WIN32
        int count = _read(_fileno(stdin), &byte, 1);
#else
        ssize_t count = read(STDIN_FILENO, &byte, 1);
#endif
        if (count < 0 && errno == EINTR) continue;
        if (count <= 0) return 0;
        if (byte == '\n') break;
        if (line.size() >= 255) throw std::runtime_error("Invalid prepared capture command");
        line += byte;
      }
      std::istringstream input(line);
      std::string action, extra;
      if (!(input >> action) || action != "start") return 0;
      for (auto &value : values) if (!(input >> value)) throw std::runtime_error("Missing prepared capture settings");
      if (input >> extra) {
        if (extra == "exclude-discord") exclude_discord_audio = true;
        else if (extra == "include-discord") exclude_discord_audio = false;
        else throw std::runtime_error("Invalid prepared capture settings");
        if (input >> extra) throw std::runtime_error("Invalid prepared capture settings");
      }
    } else {
      if (argc < 6) throw std::runtime_error("Usage: gameroom-local width height fps kbps h264|hevc|av1 [--window target]");
      for (int index = 0; index < 5; ++index) values[index] = argv[index + (probe_encoder ? 2 : 1)];
    }
    Settings settings{number(values[0].c_str(), 2, 8192), number(values[1].c_str(), 2, 8192), number(values[2].c_str(), 1, 240), number(values[3].c_str(), 1000, 300000), values[4]};
    if (settings.width % 2 || settings.height % 2) throw std::runtime_error("Local capture needs even width and height");
    if (settings.codec != "h264" && settings.codec != "hevc" && settings.codec != "av1") throw std::runtime_error("Unknown local codec");
    if (probe_encoder) {
      FILE *file = argc == 8 ? fopen(argv[7], "wb") : nullptr;
      if (argc == 8 && !file) throw std::runtime_error("Cannot create encoder probe output");
      std::unique_ptr<FILE, decltype(&fclose)> output(file, fclose);
      unsigned packets = 0, idrs = 0;
      auto encoder = open_encoder(settings, [&](const uint8_t *data, size_t length, bool idr, int64_t) {
        ++packets; if (idr) ++idrs;
        if (file && fwrite(data, 1, length, file) != length) throw std::runtime_error("Cannot write encoder probe output");
      });
      Image image;
      image.width = settings.width; image.height = settings.height; image.stride = image.width * 4;
      image.pixels.assign(size_t(image.stride) * image.height, 128);
      const auto began = clock::now();
      for (int index = 0; index < 120; ++index) {
        image.pixels[size_t(index % image.height) * image.stride] = uint8_t(index);
        encoder->encode(image, int64_t(index) * 1000000 / settings.fps, index == 0 || index == 60);
      }
      if (!packets) throw std::runtime_error("The encoder produced no video");
      printf("{\"protocol\":1,\"codec\":%s,\"encoder\":%s,\"width\":%d,\"height\":%d,\"fps\":%d,\"bitrate\":%d,\"frames\":120,\"packets\":%u,\"idrs\":%u,\"elapsed_ms\":%lld}\n",
        json_string(encoder->codec()).c_str(), json_string(encoder->name()).c_str(), settings.width, settings.height, settings.fps, settings.bitrate,
        packets, idrs, static_cast<long long>(std::chrono::duration_cast<std::chrono::milliseconds>(clock::now() - began).count()));
      return 0;
    }
    bool test = false;
    for (int index = 6; index < argc; ++index) {
      if (strcmp(argv[index], "--test-pattern") == 0) test = true;
      else if (strcmp(argv[index], "--window") == 0 && index + 1 < argc) window_target = argv[++index];
      else if (strcmp(argv[index], "--exclude-discord-audio") == 0) exclude_discord_audio = true;
      else throw std::runtime_error("Unknown capture option");
    }
    if (test && !window_target.empty()) throw std::runtime_error("Test pattern cannot select a window");
    std::thread(control).detach();
    if (!test && !display) display = open_display();
    if (stopped) return 0;
    Image image;
    if (test) {
      image.width = settings.width; image.height = settings.height; image.stride = image.width * 4;
      image.pixels.assign(size_t(image.stride) * image.height, 128);
    } else {
      auto deadline = clock::now() + std::chrono::seconds(15);
      while (!stopped && !display->snapshot(image)) {
        if (clock::now() > deadline) throw std::runtime_error("The selected screen did not produce any frames");
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
      }
    }
    if (stopped) return 0;
    auto encoder = open_encoder(settings, [&](const uint8_t *data, size_t length, bool idr, int64_t pts) {
      record(1, data, length, idr, uint64_t(std::max<int64_t>(0, pts)), 1000000 / settings.fps);
    }, test);
    video_codec = encoder->codec() == "av1" ? 3 : encoder->codec() == "hevc" ? 2 : 1;
    // Exactly one bounded JSON line precedes binary records on stdout.
    printf("{\"protocol\":1,\"codec\":\"%s\",\"encoder\":\"%s\"}\n", encoder->codec().c_str(), encoder->name().c_str());
    fflush(stdout);
    epoch = clock::now();
    if (display) {
      selected_source_type = display->selected_type();
      selected_source_title = display->selected_title();
    }
    if (!test) std::thread(audio).detach();
    auto next = epoch;
    auto interval = std::chrono::nanoseconds(1000000000 / settings.fps);
    while (!stopped) {
      encoder->encode(image, int64_t(elapsed_us()), keyframe.exchange(false));
      next += interval;
      // Drop missed pacing slots instead of creating an unbounded frame queue.
      if (next < clock::now()) next = clock::now();
      std::this_thread::sleep_until(next);
      if (!test && !stopped) display->snapshot(image);
    }
  } catch (const std::exception &error) {
    fprintf(stderr, "Local capture: %s\n", error.what());
    result = 1;
  }
  // Avoid running library teardown while an OS audio/portal read is blocked.
  // No global desktop state, audio routing, or persistent host is installed.
  fflush(stderr);
  std::_Exit(result);
}
