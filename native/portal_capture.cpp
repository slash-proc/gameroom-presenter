// Wayland capture through the desktop's consent portal and PipeWire remote.
// CPU frames are negotiated explicitly; no unrestricted XWayland fallback.
#include "local_capture.h"
#include <cstdio>
#include <cerrno>
#include <cstring>
#include <cstdlib>
#include <fstream>
#include <mutex>
#include <stdexcept>
#include <thread>
#include <gio/gio.h>
#include <gio/gunixfdlist.h>
#include <pipewire/pipewire.h>
#include <spa/param/video/format-utils.h>
#include <spa/buffer/meta.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <unistd.h>

namespace local_capture {
namespace {
constexpr const char *service = "org.freedesktop.portal.Desktop";
constexpr const char *object = "/org/freedesktop/portal/desktop";
constexpr const char *screen_cast = "org.freedesktop.portal.ScreenCast";
template<class T> using GOwner = std::unique_ptr<T, void(*)(T*)>;
using Variant = GOwner<GVariant>;
uint32_t available_sources(GDBusConnection *bus) {
  GError *error = nullptr;
  Variant reply(g_dbus_connection_call_sync(bus, service, object, "org.freedesktop.DBus.Properties", "Get",
    g_variant_new("(ss)", screen_cast, "AvailableSourceTypes"), G_VARIANT_TYPE("(v)"),
    G_DBUS_CALL_FLAGS_NONE, 3000, nullptr, &error), g_variant_unref);
  if (!reply) {
    std::string message = error ? error->message : "No capture sources are available";
    g_clear_error(&error);
    throw std::runtime_error("Desktop sharing portal: " + message);
  }
  Variant wrapped(g_variant_get_child_value(reply.get(), 0), g_variant_unref);
  Variant value(g_variant_get_variant(wrapped.get()), g_variant_unref);
  if (!g_variant_is_of_type(value.get(), G_VARIANT_TYPE_UINT32)) throw std::runtime_error("Invalid desktop sharing capabilities");
  return g_variant_get_uint32(value.get()) & 3;
}
class PortalDisplay final : public Display {
  GDBusConnection *bus = nullptr;
  std::string session;
  pw_thread_loop *loop = nullptr;
  pw_context *context = nullptr;
  pw_core *core = nullptr;
  pw_stream *stream = nullptr;
  spa_hook listener{};
  spa_video_info_raw format{};
  std::mutex mutex;
  Image latest;
  std::string failure;
  unsigned serial = 0;
  bool have_frame = false;
  uint32_t selected_source = 0;

  void close_object(const std::string &path, const char *interface) {
    if (!bus || path.empty()) return;
    GVariant *reply = g_dbus_connection_call_sync(bus, service, path.c_str(), interface, "Close", nullptr,
      nullptr, G_DBUS_CALL_FLAGS_NONE, 1000, nullptr, nullptr);
    if (reply) g_variant_unref(reply);
  }
  Variant request(const char *method, GVariant *parameters, const std::string &token) {
    std::string sender = g_dbus_connection_get_unique_name(bus);
    sender.erase(0, 1);
    for (char &character : sender) if (character == '.') character = '_';
    std::string path = "/org/freedesktop/portal/desktop/request/" + sender + "/" + token;
    struct Response { bool done = false; unsigned code = 2; GVariant *values = nullptr; } response;
    guint subscription = g_dbus_connection_signal_subscribe(bus, service, "org.freedesktop.portal.Request", "Response",
      path.c_str(), nullptr, G_DBUS_SIGNAL_FLAGS_NONE,
      [](GDBusConnection *, const gchar *, const gchar *, const gchar *, const gchar *, GVariant *params, gpointer data) {
        auto &value = *static_cast<Response *>(data);
        g_variant_get(params, "(u@a{sv})", &value.code, &value.values);
        value.done = true;
      }, &response, nullptr);
    GError *error = nullptr;
    GVariant *reply = g_dbus_connection_call_sync(bus, service, object, screen_cast, method, parameters,
      G_VARIANT_TYPE("(o)"), G_DBUS_CALL_FLAGS_NONE, 10000, nullptr, &error);
    if (reply) g_variant_unref(reply);
    auto deadline = clock::now() + std::chrono::seconds(120);
    while (reply && !response.done && !stopped && clock::now() < deadline) {
      while (g_main_context_iteration(nullptr, false)) {}
      std::this_thread::sleep_for(std::chrono::milliseconds(10));
    }
    g_dbus_connection_signal_unsubscribe(bus, subscription);
    if (!response.done) close_object(path, "org.freedesktop.portal.Request");
    Variant values(response.values, g_variant_unref);
    if (error) {
      std::string message = error->message;
      g_error_free(error);
      throw std::runtime_error("Desktop sharing portal: " + message);
    }
    if (!response.done || response.code != 0)
      throw std::runtime_error(stopped ? "Screen sharing stopped" : "Screen sharing was cancelled or the desktop portal could not grant capture permission");
    return values;
  }
  std::string options(GVariantBuilder &builder) {
    std::string token = "gameroom_" + std::to_string(getpid()) + "_" + std::to_string(++serial);
    g_variant_builder_init(&builder, G_VARIANT_TYPE_VARDICT);
    g_variant_builder_add(&builder, "{sv}", "handle_token", g_variant_new_string(token.c_str()));
    return token;
  }
  static void state_changed(void *data, pw_stream_state, pw_stream_state state, const char *error) {
    auto &self = *static_cast<PortalDisplay *>(data);
    std::lock_guard lock(self.mutex);
    if (state == PW_STREAM_STATE_ERROR) self.failure = error ? error : "PipeWire screen stream failed";
    if (state == PW_STREAM_STATE_UNCONNECTED && self.have_frame) self.failure = "Screen sharing ended";
  }
  static void param_changed(void *data, uint32_t id, const spa_pod *parameter) {
    auto &self = *static_cast<PortalDisplay *>(data);
    if (!parameter || id != SPA_PARAM_Format) return;
    spa_format_video_raw_parse(parameter, &self.format);
    uint8_t bytes[1024];
    spa_pod_builder builder = SPA_POD_BUILDER_INIT(bytes, sizeof(bytes));
    const spa_pod *params[] = {
      static_cast<const spa_pod *>(spa_pod_builder_add_object(&builder,
        SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
        SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int((1 << SPA_DATA_MemPtr) | (1 << SPA_DATA_MemFd))))
    };
    pw_stream_update_params(self.stream, params, 1);
  }
  static void process(void *data) {
    auto &self = *static_cast<PortalDisplay *>(data);
    pw_buffer *buffer = nullptr, *previous = nullptr;
    while ((buffer = pw_stream_dequeue_buffer(self.stream))) {
      if (previous) pw_stream_queue_buffer(self.stream, previous);
      previous = buffer;
    }
    if (!previous) return;
    auto *native = previous->buffer;
    if (native->n_datas && self.format.size.width && self.format.size.height) {
      const auto &plane = native->datas[0];
      if (plane.chunk && plane.chunk->size && !(plane.chunk->flags & SPA_CHUNK_FLAG_CORRUPTED)) {
        void *mapping = MAP_FAILED;
        auto *source = static_cast<uint8_t *>(plane.data);
        if (!source && plane.type == SPA_DATA_MemFd) {
          mapping = mmap(nullptr, plane.maxsize + plane.mapoffset, PROT_READ, MAP_SHARED, plane.fd, 0);
          if (mapping != MAP_FAILED) source = static_cast<uint8_t *>(mapping) + plane.mapoffset;
        }
        int width = int(self.format.size.width), height = int(self.format.size.height);
        int stride = plane.chunk->stride;
        if (source && width <= 16384 && height <= 16384 && stride >= width * 4 &&
            uint64_t(plane.chunk->offset) + uint64_t(height - 1) * stride + uint64_t(width) * 4 <= plane.maxsize) {
          std::lock_guard lock(self.mutex);
          self.latest.width = width; self.latest.height = height; self.latest.stride = width * 4;
          self.latest.pixels.resize(size_t(width) * height * 4);
          for (int row = 0; row < height; ++row) {
            const auto *from = source + plane.chunk->offset + size_t(row) * stride;
            auto *to = self.latest.pixels.data() + size_t(row) * width * 4;
            memcpy(to, from, size_t(width) * 4);
            if (self.format.format == SPA_VIDEO_FORMAT_RGBx || self.format.format == SPA_VIDEO_FORMAT_RGBA)
              for (int col = 0; col < width; ++col) std::swap(to[col * 4], to[col * 4 + 2]);
          }
          self.have_frame = true;
        }
        if (mapping != MAP_FAILED) munmap(mapping, plane.maxsize + plane.mapoffset);
      }
    }
    pw_stream_queue_buffer(self.stream, previous);
  }
public:
  std::string selected_type() const override { return selected_source == 1 ? "desktop" : "window"; }
  ~PortalDisplay() override {
    if (loop) pw_thread_loop_stop(loop);
    if (stream) pw_stream_destroy(stream);
    if (core) pw_core_disconnect(core);
    if (context) pw_context_destroy(context);
    if (loop) pw_thread_loop_destroy(loop);
    close_object(session, "org.freedesktop.portal.Session");
    if (bus) g_object_unref(bus);
  }
  void init() {
    GError *error = nullptr;
    bus = g_bus_get_sync(G_BUS_TYPE_SESSION, nullptr, &error);
    if (!bus) {
      std::string message = error ? error->message : "No session bus";
      g_clear_error(&error);
      throw std::runtime_error("Cannot connect to desktop sharing portal: " + message);
    }
    GVariantBuilder builder;
    auto token = options(builder);
    std::string session_token = token + "_session";
    g_variant_builder_add(&builder, "{sv}", "session_handle_token", g_variant_new_string(session_token.c_str()));
    auto created = request("CreateSession", g_variant_new("(a{sv})", &builder), token);
    const char *path = nullptr;
    if (!g_variant_lookup(created.get(), "session_handle", "&s", &path)) throw std::runtime_error("Portal returned no screen session");
    session = path;
    token = options(builder);
    const uint32_t available = available_sources(bus);
    const uint32_t requested_sources = source_picker ? available : window_target.empty() ? 1 : 2;
    if (!requested_sources || (available & requested_sources) != requested_sources)
      throw std::runtime_error("This desktop does not support sharing the requested source type");
    g_variant_builder_add(&builder, "{sv}", "types", g_variant_new_uint32(requested_sources));
    g_variant_builder_add(&builder, "{sv}", "multiple", g_variant_new_boolean(false));
    g_variant_builder_add(&builder, "{sv}", "cursor_mode", g_variant_new_uint32(2));
    g_variant_builder_add(&builder, "{sv}", "persist_mode", g_variant_new_uint32(2));
    const char *token_file = getenv("GAMEROOM_PORTAL_TOKEN_FILE");
    std::string restore;
    std::string restore_file = token_file ? std::string(token_file) + (window_target.empty() ? "-desktop" : "-window") : "";
    if (!source_picker && !restore_file.empty() && !getenv("GAMEROOM_PORTAL_FRESH_SELECTION")) { std::ifstream file(restore_file); std::getline(file, restore); }
    if (!restore.empty()) g_variant_builder_add(&builder, "{sv}", "restore_token", g_variant_new_string(restore.c_str()));
    request("SelectSources", g_variant_new("(oa{sv})", session.c_str(), &builder), token);
    fprintf(stderr, "Local capture: choose a %s in the desktop sharing dialog.\n", source_picker ? "screen or window" : window_target.empty() ? "screen" : "window");
    token = options(builder);
    auto started = request("Start", g_variant_new("(osa{sv})", session.c_str(), "", &builder), token);
    const char *new_token = nullptr;
    Variant streams(g_variant_lookup_value(started.get(), "streams", G_VARIANT_TYPE("a(ua{sv})")), g_variant_unref);
    if (!streams || g_variant_n_children(streams.get()) != 1) throw std::runtime_error("Choose one screen to share");
    uint32_t node;
    Variant item(g_variant_get_child_value(streams.get(), 0), g_variant_unref);
    g_variant_get_child(item.get(), 0, "u", &node);
    Variant properties(g_variant_get_child_value(item.get(), 1), g_variant_unref);
    if (!g_variant_lookup(properties.get(), "source_type", "u", &selected_source)) {
      if (requested_sources == 3) throw std::runtime_error("The desktop portal did not identify the selected source");
      selected_source = requested_sources;
    }
    if ((selected_source != 1 && selected_source != 2) || !(requested_sources & selected_source))
      throw std::runtime_error("The desktop portal returned a different source type; choose the source again");
    if (token_file && g_variant_lookup(started.get(), "restore_token", "&s", &new_token)) {
      restore_file = std::string(token_file) + (selected_source == 1 ? "-desktop" : "-window");
      std::ofstream file(restore_file, std::ios::trunc);
      file << new_token;
    }
    g_variant_builder_init(&builder, G_VARIANT_TYPE_VARDICT);
    GUnixFDList *descriptors = nullptr;
    Variant remote(g_dbus_connection_call_with_unix_fd_list_sync(bus, service, object, screen_cast,
      "OpenPipeWireRemote", g_variant_new("(oa{sv})", session.c_str(), &builder), G_VARIANT_TYPE("(h)"),
      G_DBUS_CALL_FLAGS_NONE, 10000, nullptr, &descriptors, nullptr, &error), g_variant_unref);
    if (!remote) {
      std::string message = error ? error->message : "No PipeWire remote";
      g_clear_error(&error);
      throw std::runtime_error(message);
    }
    int handle;
    g_variant_get(remote.get(), "(h)", &handle);
    int fd = g_unix_fd_list_get(descriptors, handle, nullptr);
    g_object_unref(descriptors);
    if (fd < 0) throw std::runtime_error("Portal returned an invalid PipeWire descriptor");
    connect_pipewire(fd, node);
  }
  void connect_pipewire(int fd, uint32_t node) {
    pw_init(nullptr, nullptr);
    loop = pw_thread_loop_new("gameroom-screen", nullptr);
    if (!loop) { int status = errno; close(fd); throw std::runtime_error(std::string("Cannot create PipeWire loop: ") + strerror(status)); }
    context = pw_context_new(pw_thread_loop_get_loop(loop), nullptr, 0);
    if (!context) { int status = errno; close(fd); throw std::runtime_error(std::string("Cannot create PipeWire context: ") + strerror(status)); }
    core = pw_context_connect_fd(context, fd, nullptr, 0); // consumes fd
    if (!core) throw std::runtime_error(std::string("Cannot connect to portal PipeWire remote: ") + strerror(errno));
    stream = pw_stream_new(core, "Gameroom screen", pw_properties_new(
      PW_KEY_MEDIA_TYPE, "Video", PW_KEY_MEDIA_CATEGORY, "Capture", PW_KEY_MEDIA_ROLE, "Screen", nullptr));
    if (!stream) throw std::runtime_error("Cannot create PipeWire screen stream");
    static const pw_stream_events events = [] {
      pw_stream_events value{};
      value.version = PW_VERSION_STREAM_EVENTS;
      value.state_changed = state_changed; value.param_changed = param_changed; value.process = process;
      return value;
    }();
    pw_stream_add_listener(stream, &listener, &events, this);
    uint8_t bytes[1024];
    spa_pod_builder pod = SPA_POD_BUILDER_INIT(bytes, sizeof(bytes));
    const spa_pod *parameters[] = {static_cast<const spa_pod *>(spa_pod_builder_add_object(&pod,
      SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat,
      SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video), SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
      SPA_FORMAT_VIDEO_format, SPA_POD_CHOICE_ENUM_Id(4, SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRA, SPA_VIDEO_FORMAT_RGBx, SPA_VIDEO_FORMAT_RGBA)))};
    // The portal returns a node id, not an object serial for target.object.
    if (pw_stream_connect(stream, PW_DIRECTION_INPUT, node,
        pw_stream_flags(PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS), parameters, 1) < 0 || pw_thread_loop_start(loop) < 0)
      throw std::runtime_error("Cannot start PipeWire screen capture");
  }
  bool snapshot(Image &image) override {
    std::lock_guard lock(mutex);
    if (!failure.empty()) throw std::runtime_error(failure);
    if (!have_frame) return false;
    image = latest;
    return true;
  }
};
} // namespace
bool portal_picker_available() {
  GError *error = nullptr;
  GOwner<GDBusConnection> bus(g_bus_get_sync(G_BUS_TYPE_SESSION, nullptr, &error), [](GDBusConnection *connection) { g_object_unref(connection); });
  if (!bus) {
    std::string message = error ? error->message : "No session bus";
    g_clear_error(&error);
    throw std::runtime_error("Desktop sharing portal: " + message);
  }
  return available_sources(bus.get()) != 0;
}
std::unique_ptr<Display> open_portal_display() {
  auto display = std::make_unique<PortalDisplay>();
  display->init();
  return display;
}
void smoke_test_pipewire() {
  // Exercise configuration, SPA support, the native protocol module and video
  // node export without contacting a desktop, portal, or user's PipeWire server.
  int descriptors[2];
  if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, descriptors) < 0)
    throw std::runtime_error("Cannot create PipeWire test connection");
  struct Peer { int fd; ~Peer() { close(fd); } } peer{descriptors[1]};
  PortalDisplay display;
  display.connect_pipewire(descriptors[0], PW_ID_ANY);
}
} // namespace local_capture
