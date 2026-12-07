#include <chrono>
#include <thread>
#include <X11/Xlib.h>
#include <X11/Xatom.h>
#include <unistd.h>
int main(int argc, char **) {
  Display *display = XOpenDisplay(nullptr);
  if (!display) return 1;
  Window root = DefaultRootWindow(display);
  bool window_only = argc > 1;
  Window window = XCreateSimpleWindow(display, root, window_only ? 200 : 0, window_only ? 160 : 0,
    window_only ? 640 : 1280, window_only ? 360 : 720, 0, 0, 0);
  XStoreName(display, window, "Gameroom capture test window");
  unsigned long pid = getpid();
  XChangeProperty(display, window, XInternAtom(display, "_NET_WM_PID", False), XA_CARDINAL, 32, PropModeReplace,
    reinterpret_cast<unsigned char *>(&pid), 1);
  XMapRaised(display, window);
  GC brush = XCreateGC(display, window, 0, nullptr);
  Window overlay = 0;
  if (window_only) {
    overlay = XCreateSimpleWindow(display, root, 200, 160, 640, 360, 0, 0, 0xffffff);
    XMapRaised(display, overlay);
  }
  const unsigned long colors[]{0xd53b42, 0x37b878, 0x365ce3};
  for (int frame = 0; frame < 36000; ++frame) {
    XSetForeground(display, brush, colors[(frame / 5) % 3]);
    XFillRectangle(display, window, brush, 0, 0, 1280, 720);
    XFlush(display);
    std::this_thread::sleep_for(std::chrono::milliseconds(50));
  }
  XFreeGC(display, brush);
  if (overlay) XDestroyWindow(display, overlay);
  XDestroyWindow(display, window);
  XCloseDisplay(display);
}
