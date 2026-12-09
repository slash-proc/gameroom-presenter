// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from LizardByte/Sunshine's X11 and PulseAudio backends; see README.md.
#include "local_capture.h"
#include <algorithm>
#include <cctype>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <fstream>
#include <map>
#include <mutex>
#include <stdexcept>
#include <thread>
#include <sstream>
#include <unistd.h>
#include <pipewire/pipewire.h>
#include <spa/param/audio/format-utils.h>
#include <X11/Xatom.h>
#include <X11/extensions/Xcomposite.h>
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/extensions/Xfixes.h>
#include <X11/extensions/Xrandr.h>
#include <pulse/simple.h>
#include <pulse/error.h>

namespace local_capture {
std::unique_ptr<Display> open_portal_display();
namespace {
bool wayland() {
  const char *session = getenv("XDG_SESSION_TYPE");
  return (session && strcmp(session, "wayland") == 0) || getenv("WAYLAND_DISPLAY");
}
unsigned long window_pid(::Display *display, Window window) {
  Atom type; int format; unsigned long count, remaining; unsigned char *data = nullptr;
  unsigned long pid = 0;
  if (XGetWindowProperty(display, window, XInternAtom(display, "_NET_WM_PID", False), 0, 1, False,
      XA_CARDINAL, &type, &format, &count, &remaining, &data) == Success && data && format == 32 && count)
    pid = *reinterpret_cast<unsigned long *>(data);
  if (data) XFree(data);
  return pid;
}
int x_error = 0;
int capture_error(::Display *, XErrorEvent *event) { x_error = event->error_code; return 0; }
class XDisplayCapture final : public Display {
  ::Display *display = nullptr;
  Window selected = 0;
  unsigned long selected_pid = 0;
  Pixmap pixmap = 0;
  int pixmap_width = 0, pixmap_height = 0;
  unsigned read_failures = 0;
public:
  XDisplayCapture() {
    XInitThreads();
    display = XOpenDisplay(nullptr);
    if (!display) throw std::runtime_error("Cannot open the X11 desktop. Start Gameroom in your desktop session.");
    XSetErrorHandler(capture_error);
    if (!window_target.empty()) {
      char extra;
      if (sscanf(window_target.c_str(), "x11/%lx/%lu%c", &selected, &selected_pid, &extra) != 2 || !selected)
        throw std::runtime_error("Choose an application window on this desktop again");
      XCompositeRedirectWindow(display, selected, CompositeRedirectAutomatic);
      XSync(display, False);
      if (x_error) throw std::runtime_error("Cannot capture the selected application window");
    }
  }
  ~XDisplayCapture() override {
    if (display) {
      if (pixmap) XFreePixmap(display, pixmap);
      if (selected) XCompositeUnredirectWindow(display, selected, CompositeRedirectAutomatic);
      XCloseDisplay(display);
    }
  }
  bool snapshot(Image &image) override {
    Window root = DefaultRootWindow(display);
    XWindowAttributes attributes{};
    if (!XGetWindowAttributes(display, root, &attributes)) throw std::runtime_error("Cannot read X11 desktop");
    int x = 0, y = 0, width = attributes.width, height = attributes.height;
    Visual *visual = attributes.visual;
    // Choose the primary output, then the first connected output. Refresh each
    // snapshot so hotplug and resolution changes do not leave stale coordinates.
    XRRScreenResources *resources = selected ? nullptr : XRRGetScreenResourcesCurrent(display, root);
    RROutput primary = XRRGetOutputPrimary(display, root);
    if (resources) {
      bool chosen = false;
      for (int pass = 0; pass < 2 && !chosen; ++pass) {
        for (int index = 0; index < resources->noutput; ++index) {
          RROutput output = resources->outputs[index];
          if (pass == 0 && output != primary) continue;
          XRROutputInfo *info = XRRGetOutputInfo(display, resources, output);
          if (info && info->connection == RR_Connected && info->crtc) {
            XRRCrtcInfo *crtc = XRRGetCrtcInfo(display, resources, info->crtc);
            if (crtc && crtc->width && crtc->height) {
              x = crtc->x; y = crtc->y; width = crtc->width; height = crtc->height;
              chosen = true;
            }
            if (crtc) XRRFreeCrtcInfo(crtc);
          }
          if (info) XRRFreeOutputInfo(info);
          if (chosen) break;
        }
      }
      XRRFreeScreenResources(resources);
    }
    Drawable drawable = root;
    int capture_x = x, capture_y = y;
    if (selected) {
      x_error = 0;
      XWindowAttributes attr{};
      if (!XGetWindowAttributes(display, selected, &attr) ||
          (selected_pid && window_pid(display, selected) != selected_pid))
        throw std::runtime_error("The selected application window closed; choose a window again");
      if (attr.map_state != IsViewable) throw std::runtime_error("Restore the selected application window before streaming");
      width = attr.width; height = attr.height;
      visual = attr.visual;
      if (!pixmap || width != pixmap_width || height != pixmap_height) {
        if (pixmap) XFreePixmap(display, pixmap);
        pixmap = XCompositeNameWindowPixmap(display, selected);
        pixmap_width = width; pixmap_height = height;
      }
      Window child;
      XTranslateCoordinates(display, selected, root, 0, 0, &x, &y, &child);
      XSync(display, False);
      if (x_error || !pixmap) throw std::runtime_error("Cannot read the selected application window");
      drawable = pixmap; capture_x = capture_y = 0;
    }
    XImage *frame = XGetImage(display, drawable, capture_x, capture_y, width, height, AllPlanes, ZPixmap);
    if (!frame && selected && ++read_failures <= 3) return false; // A resize can race with readback.
    if (!frame) throw std::runtime_error("X11 screen capture failed");
    read_failures = 0;
    if (frame->bits_per_pixel != 32 || frame->byte_order != LSBFirst ||
        visual->red_mask != 0xff0000 || visual->green_mask != 0xff00 || visual->blue_mask != 0xff) {
      XDestroyImage(frame);
      throw std::runtime_error("Local capture requires a 24/32-bit X11 desktop");
    }
    image.width = width; image.height = height; image.stride = width * 4;
    image.pixels.resize(size_t(image.stride) * height);
    for (int row = 0; row < height; ++row)
      memcpy(image.pixels.data() + size_t(row) * image.stride,
        frame->data + size_t(row) * frame->bytes_per_line, image.stride);
    XDestroyImage(frame);
    XFixesCursorImage *cursor = XFixesGetCursorImage(display);
    if (cursor) {
      int left = cursor->x - cursor->xhot - x, top = cursor->y - cursor->yhot - y;
      for (int row = 0; row < cursor->height; ++row) {
        if (top + row < 0 || top + row >= height) continue;
        for (int col = 0; col < cursor->width; ++col) {
          if (left + col < 0 || left + col >= width) continue;
          uint32_t pixel = uint32_t(cursor->pixels[row * cursor->width + col]);
          unsigned alpha = pixel >> 24;
          auto *dest = &image.pixels[size_t(top + row) * image.stride + (left + col) * 4];
          // XFixes cursor colors are premultiplied by alpha.
          for (int component = 0; component < 3; ++component)
            dest[component] = uint8_t(std::min(255u, ((pixel >> (8 * component)) & 255) + (dest[component] * (255 - alpha) + 127) / 255));
        }
      }
      XFree(cursor);
    }
    return true;
  }
};
} // namespace

std::unique_ptr<Display> open_display() {
  if (wayland()) {
    if (!window_target.empty() && window_target != "picker") throw std::runtime_error("Choose a window in this desktop's sharing dialog");
    return open_portal_display();
  }
  return std::make_unique<XDisplayCapture>();
}

WindowList list_windows() {
  if (wayland()) {
    if (!portal_picker_available()) throw std::runtime_error("This desktop has no screen/window sharing sources");
    return {true, {}};
  }
  auto *display = XOpenDisplay(nullptr);
  if (!display) throw std::runtime_error("Cannot open the X11 desktop");
  XSetErrorHandler(capture_error);
  WindowList result;
  Window root = DefaultRootWindow(display), parent, returned, *children = nullptr;
  unsigned count = 0;
  Atom type; int format; unsigned long items = 0, remaining; unsigned char *data = nullptr;
  XGetWindowProperty(display, root, XInternAtom(display, "_NET_CLIENT_LIST", False), 0, 65536, False,
    XA_WINDOW, &type, &format, &items, &remaining, &data);
  if (data && format == 32 && items) { children = reinterpret_cast<Window *>(data); count = unsigned(items); }
  else { if (data) XFree(data); XQueryTree(display, root, &returned, &parent, &children, &count); }
  for (unsigned index = 0; index < count; ++index) {
    XWindowAttributes attr{};
    if (!XGetWindowAttributes(display, children[index], &attr) || attr.map_state != IsViewable || attr.override_redirect) continue;
    auto pid = window_pid(display, children[index]);
    if (pid == static_cast<unsigned long>(getppid())) continue;
    unsigned char *title = nullptr;
    XGetWindowProperty(display, children[index], XInternAtom(display, "_NET_WM_NAME", False), 0, 1024, False,
      XInternAtom(display, "UTF8_STRING", False), &type, &format, &items, &remaining, &title);
    std::string name;
    if (title && format == 8) name.assign(reinterpret_cast<char *>(title), items);
    if (title) XFree(title);
    if (name.empty()) {
      char *legacy = nullptr;
      if (XFetchName(display, children[index], &legacy) && legacy) {
        for (const unsigned char *p = reinterpret_cast<unsigned char *>(legacy); *p; ++p) {
          if (*p < 128) name += char(*p); else { name += char(0xc0 | (*p >> 6)); name += char(0x80 | (*p & 63)); }
        }
        XFree(legacy);
      }
    }
    if (name.empty()) continue;
    std::ostringstream id; id << "x11/" << std::hex << children[index] << '/' << std::dec << pid;
    result.windows.push_back({id.str(), name});
  }
  if (children) XFree(children);
  XCloseDisplay(display);
  return result;
}

unsigned long parse_x11_pid() {
  if (window_target.empty()) return 0;
  unsigned long wid = 0, pid = 0;
  char extra = 0;
  if (sscanf(window_target.c_str(), "x11/%lx/%lu%c", &wid, &pid, &extra) == 2 && pid) return pid;
  return 0;
}

bool contains_ci(const std::string &haystack, const std::string &needle) {
  if (needle.empty() || haystack.size() < needle.size()) return false;
  auto it = std::search(haystack.begin(), haystack.end(), needle.begin(), needle.end(),
    [](unsigned char a, unsigned char b) { return std::tolower(a) == std::tolower(b); });
  return it != haystack.end();
}

bool is_descendant_pid(unsigned long pid, unsigned long ancestor) {
  for (int hop = 0; hop < 32 && pid > 1; ++hop) {
    if (pid == ancestor) return true;
    std::ifstream stat("/proc/" + std::to_string(pid) + "/stat");
    std::string line;
    if (!std::getline(stat, line)) break;
    auto rparen = line.rfind(')');
    if (rparen == std::string::npos || rparen + 2 >= line.size()) break;
    std::istringstream rest(line.substr(rparen + 2));
    char state = 0;
    unsigned long ppid = 0;
    if (!(rest >> state >> ppid) || ppid == pid) break;
    pid = ppid;
  }
  return false;
}

bool is_discord_app(const std::string &name, const std::string &binary) {
  return contains_ci(name, "discord") || contains_ci(binary, "discord") ||
         contains_ci(name, "vesktop") || contains_ci(binary, "vesktop") ||
         contains_ci(name, "webcord") || contains_ci(binary, "webcord");
}

bool matches_window_app(unsigned long target_pid, const std::string &target_title,
    unsigned long node_pid, const std::string &name, const std::string &binary) {
  if (target_pid != 0 && node_pid != 0) return is_descendant_pid(node_pid, target_pid);
  if (!target_title.empty()) {
    if (!name.empty() && (contains_ci(target_title, name) || contains_ci(name, target_title))) return true;
    if (!binary.empty() && contains_ci(target_title, binary)) return true;
  }
  return false;
}

struct PwAudioCapture {
  const AudioSink &sink;
  unsigned long target_pid = 0;
  std::string target_title;
  bool per_window = false;
  bool exclude_discord = false;

  pw_thread_loop *loop = nullptr;
  pw_context *context = nullptr;
  pw_core *core = nullptr;
  pw_registry *registry = nullptr;
  spa_hook registry_listener{};
  pw_stream *stream = nullptr;
  spa_hook stream_listener{};

  uint32_t our_node_id = SPA_ID_INVALID;
  uint32_t our_fl = SPA_ID_INVALID;
  uint32_t our_fr = SPA_ID_INVALID;
  bool failed = false;

  struct OutputPort {
    uint32_t id = SPA_ID_INVALID;
    std::string channel;
  };
  struct BoundNode {
    PwAudioCapture *self = nullptr;
    uint32_t id = SPA_ID_INVALID;
    pw_proxy *proxy = nullptr;
    spa_hook listener{};
  };
  std::map<uint32_t, std::unique_ptr<BoundNode>> bound_nodes;
  std::map<uint32_t, std::vector<OutputPort>> node_ports;
  std::map<uint32_t, bool> allowed_nodes;
  struct LinkEntry {
    uint32_t out_node = SPA_ID_INVALID;
    uint32_t out_port = SPA_ID_INVALID;
    uint32_t in_port = SPA_ID_INVALID;
    pw_proxy *proxy = nullptr;
  };
  std::vector<LinkEntry> links;

  PwAudioCapture(const AudioSink &s, unsigned long pid, std::string title, bool window, bool exclude)
    : sink(s), target_pid(pid), target_title(std::move(title)), per_window(window), exclude_discord(exclude) {}

  ~PwAudioCapture() {
    if (loop) pw_thread_loop_lock(loop);
    for (auto &l : links) {
      if (l.proxy) pw_proxy_destroy(l.proxy);
    }
    links.clear();
    for (auto &[id, bn] : bound_nodes) {
      spa_hook_remove(&bn->listener);
      if (bn->proxy) pw_proxy_destroy(bn->proxy);
    }
    bound_nodes.clear();
    if (registry) { spa_hook_remove(&registry_listener); pw_proxy_destroy(reinterpret_cast<pw_proxy *>(registry)); }
    if (stream) { spa_hook_remove(&stream_listener); pw_stream_destroy(stream); }
    if (loop) pw_thread_loop_unlock(loop);
    if (loop) pw_thread_loop_stop(loop);
    if (core) pw_core_disconnect(core);
    if (context) pw_context_destroy(context);
    if (loop) pw_thread_loop_destroy(loop);
  }

  bool has_link(uint32_t out_port, uint32_t in_port) const {
    for (const auto &l : links) if (l.out_port == out_port && l.in_port == in_port) return true;
    return false;
  }

  void unlink_node(uint32_t node_id) {
    for (auto it = links.begin(); it != links.end();) {
      if (it->out_node == node_id) {
        if (it->proxy) pw_proxy_destroy(it->proxy);
        it = links.erase(it);
      } else {
        ++it;
      }
    }
  }

  void create_link(uint32_t out_node, uint32_t out_port, uint32_t in_port) {
    if (our_node_id == SPA_ID_INVALID || in_port == SPA_ID_INVALID || has_link(out_port, in_port)) return;
    pw_properties *props = pw_properties_new(
      PW_KEY_LINK_OUTPUT_NODE, std::to_string(out_node).c_str(),
      PW_KEY_LINK_OUTPUT_PORT, std::to_string(out_port).c_str(),
      PW_KEY_LINK_INPUT_NODE, std::to_string(our_node_id).c_str(),
      PW_KEY_LINK_INPUT_PORT, std::to_string(in_port).c_str(),
      PW_KEY_OBJECT_LINGER, "false",
      nullptr);
    pw_proxy *proxy = static_cast<pw_proxy *>(
      pw_core_create_object(core, "link-factory", PW_TYPE_INTERFACE_Link, PW_VERSION_LINK, &props->dict, 0));
    pw_properties_free(props);
    if (proxy) links.push_back({out_node, out_port, in_port, proxy});
  }

  void try_link_node(uint32_t node_id) {
    if (our_node_id == SPA_ID_INVALID || (our_fl == SPA_ID_INVALID && our_fr == SPA_ID_INVALID)) return;
    if (!allowed_nodes[node_id]) return;
    auto it = node_ports.find(node_id);
    if (it == node_ports.end()) return;
    for (const auto &port : it->second) {
      if (port.channel == "FL") create_link(node_id, port.id, our_fl);
      else if (port.channel == "FR") create_link(node_id, port.id, our_fr);
      else if (port.channel == "MONO" || port.channel.empty()) {
        create_link(node_id, port.id, our_fl);
        create_link(node_id, port.id, our_fr);
      }
    }
  }

  void link_all() {
    for (const auto &[node_id, allowed] : allowed_nodes) {
      if (allowed) try_link_node(node_id);
    }
  }

  static void on_node_info(void *data, const pw_node_info *info) {
    auto &bn = *static_cast<BoundNode *>(data);
    auto &self = *bn.self;
    if (!info || !info->props) return;
    auto prop = [&](const char *key) -> std::string {
      const char *val = spa_dict_lookup(info->props, key);
      return val ? val : "";
    };
    std::string name = prop(PW_KEY_APP_NAME);
    std::string binary = prop(PW_KEY_APP_PROCESS_BINARY);
    std::string pid_str = prop(PW_KEY_APP_PROCESS_ID);
    unsigned long node_pid = pid_str.empty() ? 0 : strtoul(pid_str.c_str(), nullptr, 10);
    bool discord = is_discord_app(name, binary);
    bool capture_node = false;
    if (self.per_window) {
      capture_node = matches_window_app(self.target_pid, self.target_title, node_pid, name, binary) ||
                     (!self.exclude_discord && discord);
    } else {
      capture_node = !self.exclude_discord || !discord;
    }
    self.allowed_nodes[bn.id] = capture_node;
    if (capture_node) {
      self.try_link_node(bn.id);
    } else {
      self.unlink_node(bn.id);
    }
  }

  static void on_global(void *data, uint32_t id, uint32_t, const char *type, uint32_t, const spa_dict *props) {
    auto &self = *static_cast<PwAudioCapture *>(data);
    if (!props) return;
    auto prop = [&](const char *key) -> std::string {
      const char *val = spa_dict_lookup(props, key);
      return val ? val : "";
    };
    if (strcmp(type, PW_TYPE_INTERFACE_Node) == 0) {
      if (prop(PW_KEY_MEDIA_CLASS) != "Stream/Output/Audio") return;
      if (self.bound_nodes.count(id)) return;
      auto *proxy = static_cast<pw_proxy *>(
        pw_registry_bind(self.registry, id, PW_TYPE_INTERFACE_Node, PW_VERSION_NODE, 0));
      if (!proxy) return;
      auto bn = std::make_unique<BoundNode>();
      bn->self = &self;
      bn->id = id;
      bn->proxy = proxy;
      static const pw_node_events node_events = [] {
        pw_node_events v{};
        v.version = PW_VERSION_NODE_EVENTS;
        v.info = on_node_info;
        return v;
      }();
      pw_proxy_add_object_listener(proxy, &bn->listener, &node_events, bn.get());
      self.bound_nodes.emplace(id, std::move(bn));
    } else if (strcmp(type, PW_TYPE_INTERFACE_Port) == 0) {
      std::string node_str = prop(PW_KEY_NODE_ID);
      std::string dir = prop(PW_KEY_PORT_DIRECTION);
      std::string channel = prop(PW_KEY_AUDIO_CHANNEL);
      if (node_str.empty()) return;
      uint32_t node_id = uint32_t(strtoul(node_str.c_str(), nullptr, 10));
      if (dir == "in" && node_id == self.our_node_id) {
        if (channel == "FL" || (self.our_fl == SPA_ID_INVALID && channel != "FR")) self.our_fl = id;
        else if (channel == "FR" || self.our_fr == SPA_ID_INVALID) self.our_fr = id;
        self.link_all();
      } else if (dir == "out" && self.bound_nodes.count(node_id)) {
        self.node_ports[node_id].push_back({id, channel});
        self.try_link_node(node_id);
      }
    }
  }

  static void on_global_remove(void *data, uint32_t id) {
    auto &self = *static_cast<PwAudioCapture *>(data);
    if (auto it = self.bound_nodes.find(id); it != self.bound_nodes.end()) {
      spa_hook_remove(&it->second->listener);
      if (it->second->proxy) pw_proxy_destroy(it->second->proxy);
      self.bound_nodes.erase(it);
    }
    self.node_ports.erase(id);
    self.allowed_nodes.erase(id);
    self.unlink_node(id);
    for (auto it = self.links.begin(); it != self.links.end();) {
      if (it->out_port == id || it->in_port == id) {
        if (it->proxy) pw_proxy_destroy(it->proxy);
        it = self.links.erase(it);
      } else {
        ++it;
      }
    }
  }

  static void on_state_changed(void *data, pw_stream_state, pw_stream_state state, const char *error) {
    auto &self = *static_cast<PwAudioCapture *>(data);
    if (state == PW_STREAM_STATE_ERROR) {
      fprintf(stderr, "Local capture audio: PipeWire stream error: %s\n", error ? error : "unknown");
      self.failed = true;
      return;
    }
    uint32_t id = pw_stream_get_node_id(self.stream);
    if (id != SPA_ID_INVALID && self.our_node_id != id) {
      self.our_node_id = id;
      self.link_all();
    }
  }

  static void on_process(void *data) {
    auto &self = *static_cast<PwAudioCapture *>(data);
    pw_buffer *buffer = pw_stream_dequeue_buffer(self.stream);
    if (!buffer) return;
    spa_buffer *buf = buffer->buffer;
    if (buf->n_datas > 0 && buf->datas[0].data && buf->datas[0].chunk &&
        buf->datas[0].chunk->size >= sizeof(float) * 2) {
      const auto *samples = static_cast<const float *>(buf->datas[0].data) +
        (buf->datas[0].chunk->offset / sizeof(float));
      size_t count = buf->datas[0].chunk->size / sizeof(float);
      if (count >= 2) self.sink(samples, count);
    }
    pw_stream_queue_buffer(self.stream, buffer);
  }

  bool run() {
    pw_init(nullptr, nullptr);
    loop = pw_thread_loop_new("gameroom-audio", nullptr);
    if (!loop) return false;
    context = pw_context_new(pw_thread_loop_get_loop(loop), nullptr, 0);
    if (!context) return false;
    core = pw_context_connect(context, nullptr, 0);
    if (!core) return false;

    pw_thread_loop_lock(loop);
    stream = pw_stream_new(core, "Gameroom audio", pw_properties_new(
      PW_KEY_MEDIA_TYPE, "Audio",
      PW_KEY_MEDIA_CATEGORY, "Capture",
      PW_KEY_MEDIA_ROLE, "Screen",
      PW_KEY_NODE_NAME, "gameroom-audio-capture",
      PW_KEY_NODE_AUTOCONNECT, "false",
      PW_KEY_NODE_DONT_RECONNECT, "true",
      nullptr));
    if (!stream) { pw_thread_loop_unlock(loop); return false; }

    static const pw_stream_events stream_events = [] {
      pw_stream_events v{};
      v.version = PW_VERSION_STREAM_EVENTS;
      v.state_changed = on_state_changed;
      v.process = on_process;
      return v;
    }();
    pw_stream_add_listener(stream, &stream_listener, &stream_events, this);

    uint8_t bytes[1024];
    spa_pod_builder pod = SPA_POD_BUILDER_INIT(bytes, sizeof(bytes));
    spa_audio_info_raw info{};
    info.format = SPA_AUDIO_FORMAT_F32;
    info.rate = 48000;
    info.channels = 2;
    info.position[0] = SPA_AUDIO_CHANNEL_FL;
    info.position[1] = SPA_AUDIO_CHANNEL_FR;
    const spa_pod *params[] = {spa_format_audio_raw_build(&pod, SPA_PARAM_EnumFormat, &info)};
    if (int rc = pw_stream_connect(stream, PW_DIRECTION_INPUT, PW_ID_ANY,
        pw_stream_flags(PW_STREAM_FLAG_MAP_BUFFERS), params, 1); rc < 0) {
      fprintf(stderr, "Local capture audio: pw_stream_connect failed (%d)\n", rc);
      pw_thread_loop_unlock(loop);
      return false;
    }

    registry = pw_core_get_registry(core, PW_VERSION_REGISTRY, 0);
    if (!registry) { pw_thread_loop_unlock(loop); return false; }
    static const pw_registry_events reg_events = [] {
      pw_registry_events v{};
      v.version = PW_VERSION_REGISTRY_EVENTS;
      v.global = on_global;
      v.global_remove = on_global_remove;
      return v;
    }();
    pw_registry_add_listener(registry, &registry_listener, &reg_events, this);
    pw_thread_loop_unlock(loop);

    if (pw_thread_loop_start(loop) < 0) return false;
    while (!stopped && !failed) {
      std::this_thread::sleep_for(std::chrono::milliseconds(50));
    }
    return !failed;
  }
};

void capture_audio(const AudioSink &sink) {
  unsigned long x11_pid = parse_x11_pid();
  bool per_window = x11_pid != 0 || !selected_source_title.empty();
  if (per_window || exclude_discord_audio) {
    PwAudioCapture pw{sink, x11_pid, selected_source_title, per_window, exclude_discord_audio};
    if (pw.run()) return;
    if (stopped) return;
    fprintf(stderr, "Local capture audio: PipeWire selective capture unavailable; falling back to system output.\n");
  }
  // Load PulseAudio optionally. Video remains usable on desktops without audio.
  void *library = dlopen("libpulse-simple.so.0", RTLD_NOW | RTLD_LOCAL);
  if (!library) throw std::runtime_error("System audio unavailable: PulseAudio/PipeWire Pulse is not installed");
  auto create = reinterpret_cast<decltype(&pa_simple_new)>(dlsym(library, "pa_simple_new"));
  auto read = reinterpret_cast<decltype(&pa_simple_read)>(dlsym(library, "pa_simple_read"));
  auto release = reinterpret_cast<decltype(&pa_simple_free)>(dlsym(library, "pa_simple_free"));
  if (!create || !read || !release) throw std::runtime_error("Cannot load PulseAudio capture functions");
  pa_sample_spec spec{PA_SAMPLE_FLOAT32LE, 48000, 2};
  pa_buffer_attr attributes{uint32_t(-1), uint32_t(-1), uint32_t(-1), uint32_t(-1), 480 * 2 * sizeof(float)};
  int error = 0;
  auto *audio = create(nullptr, "Gameroom", PA_STREAM_RECORD, "@DEFAULT_MONITOR@", "Desktop audio",
    &spec, nullptr, &attributes, &error);
  if (!audio) throw std::runtime_error("Cannot capture default output audio (PulseAudio error " + std::to_string(error) + ")");
  std::vector<float> samples(480 * 2);
  while (!stopped) {
    if (read(audio, samples.data(), samples.size() * sizeof(float), &error) < 0) {
      release(audio);
      throw std::runtime_error("System audio capture disconnected");
    }
    sink(samples.data(), samples.size());
  }
  release(audio);
  dlclose(library);
}
} // namespace local_capture
