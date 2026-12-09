// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from LizardByte/Sunshine DXGI RAM and WASAPI backends; see README.md.
#include "local_capture.h"
#include <algorithm>
#include <cstdio>
#include <cstring>
#include <stdexcept>
#include <thread>
#include <sstream>
#include <windows.h>
#include <d3d11.h>
#include <d3d10.h>
#include <dxgi1_2.h>
#include <audioclient.h>
#include <mmdeviceapi.h>
#include <ks.h>
#include <ksmedia.h>
#include <shobjidl.h>
#include <tlhelp32.h>
#include "windows_wgc.h"

namespace local_capture {
namespace {
template<class T> struct Com {
  T *value = nullptr;
  Com() = default;
  Com(const Com &) = delete;
  Com &operator=(const Com &) = delete;
  ~Com() { reset(); }
  void reset() { if (value) value->Release(); value = nullptr; }
  T **put() { reset(); return &value; }
  T *operator->() const { return value; }
};
void check(HRESULT result, const char *what) {
  if (SUCCEEDED(result)) return;
  char text[32];
  snprintf(text, sizeof(text), "0x%08lx", static_cast<unsigned long>(result));
  throw std::runtime_error(std::string(what) + " (" + text + ")");
}
class DesktopCapture final : public Display {
  Com<ID3D11Device> device;
  Com<ID3D11DeviceContext> context;
  Com<IDXGIOutputDuplication> duplication;
  Com<ID3D11Texture2D> staging;
  RECT bounds{};
  DXGI_MODE_ROTATION rotation = DXGI_MODE_ROTATION_IDENTITY;
  unsigned reinitializations = 0;
  bool available = false;
  void init() {
    staging.reset(); duplication.reset(); context.reset(); device.reset();
    // Games can switch the active input desktop when returning from lock/UAC.
    HDESK desktop = OpenInputDesktop(0, FALSE, GENERIC_ALL);
    if (desktop) { SetThreadDesktop(desktop); CloseDesktop(desktop); }
    Com<IDXGIFactory1> factory;
    check(CreateDXGIFactory1(__uuidof(IDXGIFactory1), reinterpret_cast<void **>(factory.put())), "Create DXGI factory");
    for (int pass = 0; pass < 2; ++pass) {
      for (UINT index = 0;; ++index) {
        Com<IDXGIAdapter1> adapter;
        if (factory->EnumAdapters1(index, adapter.put()) == DXGI_ERROR_NOT_FOUND) break;
        for (UINT output_index = 0;; ++output_index) {
          Com<IDXGIOutput> output;
          if (adapter->EnumOutputs(output_index, output.put()) == DXGI_ERROR_NOT_FOUND) break;
          DXGI_OUTPUT_DESC desc{};
          if (FAILED(output->GetDesc(&desc)) || !desc.AttachedToDesktop) continue;
          MONITORINFO monitor{sizeof(MONITORINFO), {}, {}, 0};
          bool primary = GetMonitorInfoW(desc.Monitor, &monitor) && (monitor.dwFlags & MONITORINFOF_PRIMARY);
          if (pass == 0 && !primary) continue;
          HRESULT result = D3D11CreateDevice(adapter.value, D3D_DRIVER_TYPE_UNKNOWN, nullptr,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0, D3D11_SDK_VERSION, device.put(), nullptr, context.put());
          if (FAILED(result)) continue;
          Com<IDXGIOutput1> output1;
          if (FAILED(output->QueryInterface(__uuidof(IDXGIOutput1), reinterpret_cast<void **>(output1.put())))) continue;
          result = output1->DuplicateOutput(device.value, duplication.put());
          if (FAILED(result)) continue;
          bounds = desc.DesktopCoordinates;
          rotation = desc.Rotation;
          available = true;
          return;
        }
      }
    }
    throw std::runtime_error("Cannot capture the Windows desktop. Unlock the screen and run Gameroom in your desktop session.");
  }
  void cursor(Image &image) {
    CURSORINFO info{sizeof(CURSORINFO), 0, nullptr, {0, 0}};
    if (!GetCursorInfo(&info) || !(info.flags & CURSOR_SHOWING)) return;
    ICONINFO icon{};
    if (!GetIconInfo(info.hCursor, &icon)) return;
    BITMAP size{};
    GetObject(icon.hbmColor ? icon.hbmColor : icon.hbmMask, sizeof(size), &size);
    int width = size.bmWidth, height = icon.hbmColor ? size.bmHeight : size.bmHeight / 2;
    int left = info.ptScreenPos.x - bounds.left - int(icon.xHotspot);
    int top = info.ptScreenPos.y - bounds.top - int(icon.yHotspot);
    // Draw only the visible cursor rectangle, using the captured background.
    BITMAPINFO bitmap{};
    bitmap.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bitmap.bmiHeader.biWidth = width; bitmap.bmiHeader.biHeight = -height;
    bitmap.bmiHeader.biPlanes = 1; bitmap.bmiHeader.biBitCount = 32;
    bitmap.bmiHeader.biCompression = BI_RGB;
    void *pixels = nullptr;
    HDC dc = CreateCompatibleDC(nullptr);
    HBITMAP buffer = CreateDIBSection(dc, &bitmap, DIB_RGB_COLORS, &pixels, nullptr, 0);
    if (buffer && pixels) {
      HGDIOBJ previous = SelectObject(dc, buffer);
      memset(pixels, 0, size_t(width) * height * 4);
      auto copy = [&](bool into_cursor) {
        for (int y = 0; y < height; ++y) {
          if (top + y < 0 || top + y >= image.height) continue;
          int first = std::max(0, -left), last = std::min(width, image.width - left);
          if (last <= first) continue;
          auto *screen = image.pixels.data() + size_t(top + y) * image.stride + (left + first) * 4;
          auto *overlay = static_cast<uint8_t *>(pixels) + (size_t(y) * width + first) * 4;
          memcpy(into_cursor ? overlay : screen, into_cursor ? screen : overlay, size_t(last - first) * 4);
        }
      };
      copy(true);
      DrawIconEx(dc, 0, 0, info.hCursor, width, height, 0, nullptr, DI_NORMAL);
      GdiFlush();
      copy(false);
      SelectObject(dc, previous);
    }
    if (buffer) DeleteObject(buffer);
    if (dc) DeleteDC(dc);
    if (icon.hbmColor) DeleteObject(icon.hbmColor);
    if (icon.hbmMask) DeleteObject(icon.hbmMask);
  }
public:
  DesktopCapture() { init(); }
  bool snapshot(Image &image) override {
    if (!available) {
      try { init(); }
      catch (const std::exception &) {
        if (++reinitializations > 20) throw;
        std::this_thread::sleep_for(std::chrono::milliseconds(250));
      }
      return false;
    }
    DXGI_OUTDUPL_FRAME_INFO frame{};
    Com<IDXGIResource> resource;
    HRESULT result = duplication->AcquireNextFrame(50, &frame, resource.put());
    if (result == DXGI_ERROR_WAIT_TIMEOUT) return false;
    if (result == DXGI_ERROR_ACCESS_LOST || result == DXGI_ERROR_DEVICE_REMOVED) {
      if (++reinitializations > 20) check(result, "Desktop capture repeatedly lost the display");
      available = false;
      std::this_thread::sleep_for(std::chrono::milliseconds(100));
      return false;
    }
    check(result, "Acquire desktop frame");
    struct Release { IDXGIOutputDuplication *dup; ~Release() { dup->ReleaseFrame(); } } release{duplication.value};
    Com<ID3D11Texture2D> texture;
    check(resource->QueryInterface(__uuidof(ID3D11Texture2D), reinterpret_cast<void **>(texture.put())), "Read desktop texture");
    D3D11_TEXTURE2D_DESC desc{};
    texture->GetDesc(&desc);
    if (desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM) throw std::runtime_error("Unexpected desktop capture format");
    D3D11_TEXTURE2D_DESC current{};
    if (staging.value) staging->GetDesc(&current);
    if (!staging.value || current.Width != desc.Width || current.Height != desc.Height) {
      auto copy = desc;
      copy.Usage = D3D11_USAGE_STAGING; copy.BindFlags = 0;
      copy.CPUAccessFlags = D3D11_CPU_ACCESS_READ; copy.MiscFlags = 0;
      check(device->CreateTexture2D(&copy, nullptr, staging.put()), "Create capture staging texture");
    }
    context->CopyResource(staging.value, texture.value);
    D3D11_MAPPED_SUBRESOURCE mapped{};
    check(context->Map(staging.value, 0, D3D11_MAP_READ, 0, &mapped), "Map desktop pixels");
    bool quarter = rotation == DXGI_MODE_ROTATION_ROTATE90 || rotation == DXGI_MODE_ROTATION_ROTATE270;
    image.width = int(quarter ? desc.Height : desc.Width);
    image.height = int(quarter ? desc.Width : desc.Height);
    image.stride = image.width * 4;
    image.pixels.resize(size_t(image.stride) * image.height);
    for (int y = 0; y < image.height; ++y) {
      for (int x = 0; x < image.width; ++x) {
        int sx = x, sy = y;
        if (rotation == DXGI_MODE_ROTATION_ROTATE90) { sx = y; sy = int(desc.Height) - 1 - x; }
        else if (rotation == DXGI_MODE_ROTATION_ROTATE180) { sx = int(desc.Width) - 1 - x; sy = int(desc.Height) - 1 - y; }
        else if (rotation == DXGI_MODE_ROTATION_ROTATE270) { sx = int(desc.Width) - 1 - y; sy = x; }
        memcpy(image.pixels.data() + size_t(y) * image.stride + x * 4,
          static_cast<uint8_t *>(mapped.pData) + size_t(sy) * mapped.RowPitch + sx * 4, 4);
      }
    }
    context->Unmap(staging.value, 0);
    if (frame.PointerPosition.Visible) cursor(image);
    reinitializations = 0;
    return true;
  }
};

std::string utf8(const std::wstring &text) {
  int length = WideCharToMultiByte(CP_UTF8, 0, text.data(), int(text.size()), nullptr, 0, nullptr, nullptr);
  std::string result(size_t(length), 0);
  if (length) WideCharToMultiByte(CP_UTF8, 0, text.data(), int(text.size()), result.data(), length, nullptr, nullptr);
  return result;
}
void close_capture(IUnknown *object) {
  if (!object) return;
  Com<wgc::Closable> closable;
  if (SUCCEEDED(object->QueryInterface(wgc::closable_id, reinterpret_cast<void **>(closable.put())))) closable->Close();
}
void activate(const wchar_t *name, REFIID iid, void **output, bool instance = false) {
  HSTRING text;
  check(WindowsCreateString(name, UINT32(wcslen(name)), &text), "Create capture class name");
  HRESULT result;
  if (instance) {
    Com<IInspectable> object;
    result = RoActivateInstance(text, object.put());
    if (SUCCEEDED(result)) result = object->QueryInterface(iid, output);
  } else result = RoGetActivationFactory(text, iid, output);
  WindowsDeleteString(text);
  check(result, "Windows application capture requires Windows 10 version 1903 or later");
}
void pump_messages() {
  MSG message;
  while (PeekMessageW(&message, nullptr, 0, 0, PM_REMOVE)) {
    TranslateMessage(&message); DispatchMessageW(&message);
  }
}
class ClosedHandler final : public IUnknown {
  std::atomic<ULONG> references{1};
  std::shared_ptr<std::atomic<bool>> closed;
public:
  explicit ClosedHandler(std::shared_ptr<std::atomic<bool>> flag) : closed(std::move(flag)) {}
  HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void **result) override {
    if (!result) return E_POINTER;
    *result = nullptr;
    if (iid != IID_IUnknown && iid != wgc::closed_handler_id && iid != wgc::agile_id) return E_NOINTERFACE;
    *result = this; AddRef(); return S_OK;
  }
  ULONG STDMETHODCALLTYPE AddRef() override { return ++references; }
  ULONG STDMETHODCALLTYPE Release() override { ULONG count = --references; if (!count) delete this; return count; }
  virtual HRESULT STDMETHODCALLTYPE Invoke(IInspectable *, IInspectable *) { *closed = true; return S_OK; }
};
class WindowCapture final : public Display {
  bool initialized = false;
  HWND window = nullptr;
  DWORD pid = 0;
  Com<ID3D11Device> device;
  Com<ID3D11DeviceContext> context;
  Com<IInspectable> runtime_device;
  Com<wgc::Item> item;
  Com<wgc::Pool> pool;
  Com<wgc::Session> session;
  Com<ID3D11Texture2D> staging;
  wgc::Size size{};
  std::string title;
  std::shared_ptr<std::atomic<bool>> closed = std::make_shared<std::atomic<bool>>(false);
  Com<ClosedHandler> closed_handler;
  INT64 closed_token = 0;
  bool subscribed = false;
public:
  std::string selected_type() const override { return source_picker ? "source" : "window"; }
  std::string selected_title() const override { return title; }
  ~WindowCapture() override {
    if (subscribed) item->RemoveClosed(closed_token);
    close_capture(session.value); close_capture(pool.value);
    session.reset(); pool.reset(); item.reset(); runtime_device.reset();
    staging.reset(); context.reset(); device.reset();
    if (initialized) RoUninitialize();
  }
  void init() {
    check(RoInitialize(source_picker ? RO_INIT_SINGLETHREADED : RO_INIT_MULTITHREADED), "Initialize Windows source capture");
    initialized = true;
    if (source_picker) {
      // The WinRT picker needs an owning UI-thread HWND and a message pump.
      HWND owner = CreateWindowExW(WS_EX_TOOLWINDOW, L"STATIC", L"Gameroom", WS_POPUP,
        0, 0, 1, 1, nullptr, nullptr, GetModuleHandleW(nullptr), nullptr);
      if (!owner) throw std::runtime_error("Cannot create the capture picker owner");
      struct Owner { HWND window; ~Owner() { DestroyWindow(window); } } owned{owner};
      Com<wgc::Picker> picker;
      activate(L"Windows.Graphics.Capture.GraphicsCapturePicker", wgc::picker_id, reinterpret_cast<void **>(picker.put()), true);
      Com<IInitializeWithWindow> initialize;
      check(picker->QueryInterface(__uuidof(IInitializeWithWindow), reinterpret_cast<void **>(initialize.put())), "Initialize source picker");
      check(initialize->Initialize(owner), "Set source picker owner");
      Com<wgc::Operation> operation;
      check(picker->Pick(operation.put()), "Open Windows source picker");
      Com<wgc::AsyncInfo> info;
      check(operation->QueryInterface(wgc::async_info_id, reinterpret_cast<void **>(info.put())), "Read source picker state");
      auto deadline = clock::now() + std::chrono::seconds(120);
      INT32 status = 0;
      while (!stopped) {
        pump_messages();
        check(info->Status(&status), "Read source picker state");
        if (status != 0) break;
        if (clock::now() >= deadline) { info->Cancel(); throw std::runtime_error("Source selection timed out"); }
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
      }
      if (status == 3) { HRESULT error = E_FAIL; info->Error(&error); check(error, "Windows source picker failed"); }
      if (status != 1) throw std::runtime_error("Source selection cancelled");
      check(operation->Results(item.put()), "Read selected source");
      if (!item.value) throw std::runtime_error("Source selection cancelled");
    } else {
    unsigned long long handle; unsigned long process; char extra;
    if (sscanf(window_target.c_str(), "windows/%llx/%lu%c", &handle, &process, &extra) != 2 || !handle)
      throw std::runtime_error("Choose an application window on this computer again");
    window = reinterpret_cast<HWND>(static_cast<uintptr_t>(handle)); pid = process;
    DWORD actual = 0; GetWindowThreadProcessId(window, &actual);
    if (!IsWindow(window) || actual != pid) throw std::runtime_error("The selected window closed; choose a window again");
    Com<wgc::ItemInterop> interop;
    activate(L"Windows.Graphics.Capture.GraphicsCaptureItem", wgc::interop_id, reinterpret_cast<void **>(interop.put()));
    check(interop->CreateForWindow(window, wgc::item_id, reinterpret_cast<void **>(item.put())), "Select application window");
    }
    HSTRING name = nullptr;
    if (SUCCEEDED(item->DisplayName(&name))) {
      UINT32 length = 0; const wchar_t *text = WindowsGetStringRawBuffer(name, &length);
      title = utf8(std::wstring(text, length)); WindowsDeleteString(name);
    }
    closed_handler.value = new ClosedHandler(closed);
    check(item->AddClosed(closed_handler.value, &closed_token), "Watch selected source");
    subscribed = true;
    check(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
      nullptr, 0, D3D11_SDK_VERSION, device.put(), nullptr, context.put()), "Create window capture device");
    Com<ID3D10Multithread> threading;
    if (SUCCEEDED(context->QueryInterface(__uuidof(ID3D10Multithread), reinterpret_cast<void **>(threading.put()))))
      threading->SetMultithreadProtected(TRUE);
    Com<IDXGIDevice> dxgi;
    check(device->QueryInterface(__uuidof(IDXGIDevice), reinterpret_cast<void **>(dxgi.put())), "Open window capture DXGI device");
    check(CreateDirect3D11DeviceFromDXGIDevice(dxgi.value, runtime_device.put()), "Create WinRT graphics device");
    check(item->ContentSize(&size), "Read application window size");
    Com<wgc::PoolStatics> statics;
    activate(L"Windows.Graphics.Capture.Direct3D11CaptureFramePool", wgc::pool_statics_id, reinterpret_cast<void **>(statics.put()));
    check(statics->CreateFreeThreaded(runtime_device.value, 87 /* B8G8R8A8UIntNormalized */, 2, size, pool.put()), "Create window capture pool");
    check(pool->CreateSession(item.value, session.put()), "Create application capture session");
    Com<wgc::Session3> session3;
    if (SUCCEEDED(session->QueryInterface(wgc::session3_id, reinterpret_cast<void **>(session3.put())))) {
      session3->PutIsBorderRequired(0);
    }
    check(session->StartCapture(), "Start application capture");
  }
  bool snapshot(Image &image) override {
    if (source_picker) pump_messages();
    if (*closed) throw std::runtime_error("The selected source closed");
    if (window) {
    DWORD actual = 0; GetWindowThreadProcessId(window, &actual);
    if (!IsWindow(window) || actual != pid) throw std::runtime_error("The selected application window closed");
    if (IsIconic(window)) throw std::runtime_error("Restore the selected application window before streaming");
    }
    Com<wgc::Frame> frame;
    check(pool->NextFrame(frame.put()), "Read application capture frame");
    if (!frame.value) return false;
    struct Release { wgc::Frame *frame; ~Release() { close_capture(frame); } } release{frame.value};
    wgc::Size current;
    check(frame->ContentSize(&current), "Read application frame size");
    if (current.width <= 0 || current.height <= 0) return false;
    Com<IInspectable> surface;
    check(frame->Surface(surface.put()), "Read application surface");
    Com<wgc::DxgiAccess> access;
    check(surface->QueryInterface(wgc::dxgi_access_id, reinterpret_cast<void **>(access.put())), "Access application pixels");
    Com<ID3D11Texture2D> texture;
    check(access->GetInterface(__uuidof(ID3D11Texture2D), reinterpret_cast<void **>(texture.put())), "Read application texture");
    D3D11_TEXTURE2D_DESC desc{}, old{};
    texture->GetDesc(&desc);
    if (staging.value) staging->GetDesc(&old);
    if (!staging.value || old.Width != desc.Width || old.Height != desc.Height) {
      auto copy = desc; copy.Usage = D3D11_USAGE_STAGING; copy.BindFlags = 0;
      copy.CPUAccessFlags = D3D11_CPU_ACCESS_READ; copy.MiscFlags = 0;
      check(device->CreateTexture2D(&copy, nullptr, staging.put()), "Allocate application readback");
    }
    context->CopyResource(staging.value, texture.value);
    D3D11_MAPPED_SUBRESOURCE mapped;
    check(context->Map(staging.value, 0, D3D11_MAP_READ, 0, &mapped), "Map application pixels");
    image.width = std::min(int(desc.Width), current.width); image.height = std::min(int(desc.Height), current.height);
    image.stride = image.width * 4;
    image.pixels.resize(size_t(image.stride) * image.height);
    for (int row = 0; row < image.height; ++row)
      memcpy(image.pixels.data() + size_t(row) * image.stride, static_cast<uint8_t *>(mapped.pData) + size_t(row) * mapped.RowPitch, image.stride);
    context->Unmap(staging.value, 0);
    if (current.width != size.width || current.height != size.height) {
      close_capture(frame.value); frame.reset();
      release.frame = nullptr;
      check(pool->Recreate(runtime_device.value, 87, 2, current), "Resize application capture");
      size = current;
    }
    return true;
  }
};
} // namespace
std::unique_ptr<Display> open_display() {
  if (window_target.empty()) return std::make_unique<DesktopCapture>();
  if (window_target == "picker") source_picker = true;
  auto capture = std::make_unique<WindowCapture>(); capture->init(); return capture;
}
WindowList list_windows() {
  WindowList result;
  EnumWindows([](HWND window, LPARAM data) -> BOOL {
    if (!IsWindowVisible(window) || GetWindow(window, GW_OWNER) || (GetWindowLongPtrW(window, GWL_EXSTYLE) & WS_EX_TOOLWINDOW)) return TRUE;
    int length = GetWindowTextLengthW(window);
    if (length <= 0) return TRUE;
    DWORD pid = 0; GetWindowThreadProcessId(window, &pid);
    if (const char *parent = getenv("GAMEROOM_PRESENTER_PID"); parent && pid == strtoul(parent, nullptr, 10)) return TRUE;
    std::wstring title(size_t(length) + 1, 0);
    length = GetWindowTextW(window, title.data(), length + 1); title.resize(size_t(length));
    std::ostringstream id; id << "windows/" << std::hex << reinterpret_cast<uintptr_t>(window) << '/' << std::dec << pid;
    static_cast<WindowList *>(reinterpret_cast<void *>(data))->windows.push_back({id.str(), utf8(title)});
    return TRUE;
  }, reinterpret_cast<LPARAM>(&result));
  return result;
}

DWORD find_discord_root_pid() {
  HANDLE snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
  if (snapshot == INVALID_HANDLE_VALUE) return 0;
  struct Entry { DWORD pid, parent; };
  std::vector<Entry> matches;
  PROCESSENTRY32W pe{};
  pe.dwSize = sizeof(pe);
  if (Process32FirstW(snapshot, &pe)) {
    do {
      if (_wcsicmp(pe.szExeFile, L"Discord.exe") == 0 ||
          _wcsicmp(pe.szExeFile, L"DiscordPTB.exe") == 0 ||
          _wcsicmp(pe.szExeFile, L"DiscordCanary.exe") == 0) {
        matches.push_back({pe.th32ProcessID, pe.th32ParentProcessID});
      }
    } while (Process32NextW(snapshot, &pe));
  }
  CloseHandle(snapshot);
  if (matches.empty()) return 0;
  auto has_pid = [&](DWORD pid) {
    for (const auto &m : matches) if (m.pid == pid) return true;
    return false;
  };
  auto has_child = [&](DWORD pid) {
    for (const auto &m : matches) if (m.parent == pid && m.pid != pid) return true;
    return false;
  };
  DWORD fallback = 0;
  for (const auto &m : matches) {
    if (!has_pid(m.parent)) {
      if (has_child(m.pid)) return m.pid;
      if (!fallback) fallback = m.pid;
    }
  }
  return fallback ? fallback : matches.front().pid;
}

struct ProcessLoopbackParams {
  DWORD target_process_id;
  DWORD process_loopback_mode;
};
struct AudioClientActivationParams {
  DWORD activation_type;
  union {
    ProcessLoopbackParams process_loopback_params;
  };
};

inline constexpr GUID completion_handler_id{0x41d949ab,0x9862,0x444a,{0x80,0xf6,0xc2,0x61,0x33,0x4d,0xa5,0xeb}};

class LoopbackCompletionHandler final : public IActivateAudioInterfaceCompletionHandler {
  std::atomic<ULONG> references{1};
  HANDLE event;
public:
  HRESULT activate_hr = E_FAIL;
  Com<IAudioClient> client;
  explicit LoopbackCompletionHandler(HANDLE h) : event(h) {}
  HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void **result) override {
    if (!result) return E_POINTER;
    *result = nullptr;
    if (iid != IID_IUnknown && iid != completion_handler_id && iid != wgc::agile_id)
      return E_NOINTERFACE;
    *result = this;
    AddRef();
    return S_OK;
  }
  ULONG STDMETHODCALLTYPE AddRef() override { return ++references; }
  ULONG STDMETHODCALLTYPE Release() override {
    ULONG count = --references;
    if (!count) delete this;
    return count;
  }
  HRESULT STDMETHODCALLTYPE ActivateCompleted(IActivateAudioInterfaceAsyncOperation *op) override {
    if (op) {
      IUnknown *iface = nullptr;
      HRESULT hr = op->GetActivateResult(&activate_hr, &iface);
      if (SUCCEEDED(hr) && SUCCEEDED(activate_hr) && iface) {
        iface->QueryInterface(__uuidof(IAudioClient), reinterpret_cast<void **>(client.put()));
      }
      if (iface) iface->Release();
    }
    SetEvent(event);
    return S_OK;
  }
};

DWORD parse_window_pid() {
  if (window_target.empty()) return 0;
  unsigned long long handle = 0;
  unsigned long process = 0;
  char extra = 0;
  if (sscanf(window_target.c_str(), "windows/%llx/%lu%c", &handle, &process, &extra) == 2 && handle && process)
    return DWORD(process);
  return 0;
}

bool open_process_loopback_client(DWORD target_pid, DWORD mode, Com<IAudioClient> &out_client) {
  HMODULE mmdevapi = GetModuleHandleW(L"mmdevapi.dll");
  if (!mmdevapi) mmdevapi = LoadLibraryW(L"mmdevapi.dll");
  if (!mmdevapi) return false;
  using ActivateFn = HRESULT (WINAPI *)(const WCHAR *, REFIID, PROPVARIANT *,
    IActivateAudioInterfaceCompletionHandler *, IActivateAudioInterfaceAsyncOperation **);
  auto activate_fn = reinterpret_cast<ActivateFn>(
    reinterpret_cast<void *>(GetProcAddress(mmdevapi, "ActivateAudioInterfaceAsync")));
  if (!activate_fn) return false;

  HANDLE event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
  if (!event) return false;
  struct EventOwner { HANDLE h; ~EventOwner() { CloseHandle(h); } } owned_event{event};

  AudioClientActivationParams activation{};
  activation.activation_type = 1; // AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK
  activation.process_loopback_params.target_process_id = target_pid;
  activation.process_loopback_params.process_loopback_mode = mode;

  PROPVARIANT params{};
  params.vt = VT_BLOB;
  params.blob.cbSize = sizeof(activation);
  params.blob.pBlobData = reinterpret_cast<BYTE *>(&activation);

  Com<LoopbackCompletionHandler> handler;
  handler.value = new LoopbackCompletionHandler(event);
  Com<IActivateAudioInterfaceAsyncOperation> op;
  HRESULT hr = activate_fn(L"VAD\\Process_Loopback", __uuidof(IAudioClient), &params, handler.value, op.put());
  if (FAILED(hr)) {
    fprintf(stderr, "Local capture audio: ActivateAudioInterfaceAsync failed (0x%08lx)\n", static_cast<unsigned long>(hr));
    return false;
  }
  if (WaitForSingleObject(event, 5000) != WAIT_OBJECT_0) {
    fprintf(stderr, "Local capture audio: ActivateAudioInterfaceAsync timed out\n");
    return false;
  }
  if (FAILED(handler->activate_hr) || !handler->client.value) {
    fprintf(stderr, "Local capture audio: process loopback activation failed (0x%08lx)\n", static_cast<unsigned long>(handler->activate_hr));
    return false;
  }
  return SUCCEEDED(handler->client->QueryInterface(__uuidof(IAudioClient), reinterpret_cast<void **>(out_client.put())));
}

bool initialize_process_loopback(IAudioClient *client, const WAVEFORMATEX *format) {
  HRESULT hr = client->Initialize(AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    0, 0, format, nullptr);
  if (SUCCEEDED(hr)) return true;
  hr = client->Initialize(AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    0, 0, format, nullptr);
  if (SUCCEEDED(hr)) return true;
  fprintf(stderr, "Local capture audio: process loopback Initialize failed (0x%08lx)\n", static_cast<unsigned long>(hr));
  return false;
}

void drain_capture(IAudioCaptureClient *capture, std::vector<float> &out) {
  for (;;) {
    UINT32 count = 0;
    check(capture->GetNextPacketSize(&count), "Read audio packet size");
    if (!count) break;
    BYTE *data = nullptr;
    DWORD flags = 0;
    check(capture->GetBuffer(&data, &count, &flags, nullptr, nullptr), "Read system audio");
    if (flags & AUDCLNT_BUFFERFLAGS_SILENT) {
      out.insert(out.end(), size_t(count) * 2, 0.0f);
    } else {
      const auto *samples = reinterpret_cast<const float *>(data);
      out.insert(out.end(), samples, samples + size_t(count) * 2);
    }
    check(capture->ReleaseBuffer(count), "Release audio packet");
    if (out.size() > 48000) out.erase(out.begin(), out.end() - 48000);
  }
}

void capture_audio(const AudioSink &sink) {
  check(CoInitializeEx(nullptr, COINIT_MULTITHREADED), "Initialize system audio");
  struct Apartment { ~Apartment() { CoUninitialize(); } } apartment;
  WAVEFORMATEXTENSIBLE format{};
  format.Format.wFormatTag = WAVE_FORMAT_EXTENSIBLE;
  format.Format.nChannels = 2; format.Format.nSamplesPerSec = 48000;
  format.Format.wBitsPerSample = 32; format.Format.nBlockAlign = 8; format.Format.nAvgBytesPerSec = 384000;
  format.Format.cbSize = sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX);
  format.Samples.wValidBitsPerSample = 32;
  format.dwChannelMask = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT;
  format.SubFormat = GUID{0x00000003, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71}};
  const DWORD stream_flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

  const DWORD window_pid = parse_window_pid();
  bool warned_fallback = false;
  while (!stopped) {
    const bool track_discord = window_pid != 0 ? !exclude_discord_audio : exclude_discord_audio;
    DWORD discord_pid = track_discord ? find_discord_root_pid() : 0;
    Com<IAudioClient> client;
    Com<IAudioClient> discord_client;
    bool using_process_loopback = false;
    if (window_pid != 0) {
      if (open_process_loopback_client(window_pid, 0 /* INCLUDE */, client) &&
          initialize_process_loopback(client.value, &format.Format)) {
        using_process_loopback = true;
        fprintf(stderr, "Local capture audio: capturing window process (PID %lu)\n", static_cast<unsigned long>(window_pid));
        if (!exclude_discord_audio && discord_pid != 0 && discord_pid != window_pid) {
          if (open_process_loopback_client(discord_pid, 0 /* INCLUDE */, discord_client) &&
              initialize_process_loopback(discord_client.value, &format.Format)) {
            fprintf(stderr, "Local capture audio: mixing Discord (PID %lu)\n", static_cast<unsigned long>(discord_pid));
          } else {
            discord_client.reset();
          }
        }
      } else {
        client.reset();
        if (!warned_fallback) {
          warned_fallback = true;
          fprintf(stderr, "Local capture audio: process loopback unavailable; capturing full system output.\n");
        }
      }
    } else if (exclude_discord_audio && discord_pid != 0) {
      if (open_process_loopback_client(discord_pid, 1 /* EXCLUDE */, client) &&
          initialize_process_loopback(client.value, &format.Format)) {
        using_process_loopback = true;
        fprintf(stderr, "Local capture audio: excluding Discord (PID %lu)\n", static_cast<unsigned long>(discord_pid));
      } else {
        client.reset();
        if (!warned_fallback) {
          warned_fallback = true;
          fprintf(stderr, "Local capture audio: process loopback unavailable; capturing full system output.\n");
        }
      }
    }
    if (!using_process_loopback) {
      Com<IMMDeviceEnumerator> enumerator;
      check(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, __uuidof(IMMDeviceEnumerator),
        reinterpret_cast<void **>(enumerator.put())), "Enumerate audio outputs");
      Com<IMMDevice> device;
      check(enumerator->GetDefaultAudioEndpoint(eRender, eConsole, device.put()), "Open default audio output");
      check(device->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, reinterpret_cast<void **>(client.put())), "Open loopback audio client");
      check(client->Initialize(AUDCLNT_SHAREMODE_SHARED, stream_flags, 1000000, 0, &format.Format, nullptr), "Initialize 48 kHz stereo loopback");
    }
    Com<IAudioCaptureClient> capture;
    check(client->GetService(__uuidof(IAudioCaptureClient), reinterpret_cast<void **>(capture.put())), "Open audio capture stream");
    check(client->Start(), "Start system audio capture");
    Com<IAudioCaptureClient> discord_capture;
    if (discord_client.value) {
      if (SUCCEEDED(discord_client->GetService(__uuidof(IAudioCaptureClient), reinterpret_cast<void **>(discord_capture.put()))) &&
          SUCCEEDED(discord_client->Start())) {
        // secondary capture started
      } else {
        discord_capture.reset();
        discord_client.reset();
      }
    }
    std::vector<float> primary_pending;
    std::vector<float> discord_pending;
    auto last_pid_check = clock::now();
    while (!stopped) {
      if (track_discord && clock::now() - last_pid_check >= std::chrono::seconds(1)) {
        last_pid_check = clock::now();
        if (find_discord_root_pid() != discord_pid) break;
      }
      drain_capture(capture.value, primary_pending);
      if (discord_capture.value) drain_capture(discord_capture.value, discord_pending);
      if (!primary_pending.empty()) {
        if (!discord_pending.empty()) {
          size_t mix_count = std::min(primary_pending.size(), discord_pending.size());
          for (size_t i = 0; i < mix_count; ++i) {
            primary_pending[i] = std::clamp(primary_pending[i] + discord_pending[i], -1.0f, 1.0f);
          }
          discord_pending.erase(discord_pending.begin(), discord_pending.begin() + mix_count);
        }
        sink(primary_pending.data(), primary_pending.size());
        primary_pending.clear();
      } else if (discord_pending.size() >= 960) {
        sink(discord_pending.data(), discord_pending.size());
        discord_pending.clear();
      } else {
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
      }
    }
    if (discord_client.value) discord_client->Stop();
    client->Stop();
  }
}
} // namespace local_capture
