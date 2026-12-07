// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from LizardByte/Sunshine's X11 and PulseAudio backends; see README.md.
#include "local_capture.h"
#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <stdexcept>
#include <thread>
#include <sstream>
#include <unistd.h>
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

void capture_audio(const AudioSink &sink) {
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
