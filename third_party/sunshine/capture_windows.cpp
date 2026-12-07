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
  HRESULT apartment = RoInitialize(RO_INIT_SINGLETHREADED);
  if (SUCCEEDED(apartment)) {
    try {
      Com<wgc::SessionStatics> support;
      activate(L"Windows.Graphics.Capture.GraphicsCaptureSession", wgc::session_statics_id, reinterpret_cast<void **>(support.put()));
      BYTE supported = 0;
      check(support->IsSupported(&supported), "Check capture support");
      if (supported) {
        Com<wgc::Picker> picker;
        activate(L"Windows.Graphics.Capture.GraphicsCapturePicker", wgc::picker_id, reinterpret_cast<void **>(picker.put()), true);
        result.picker = true;
      }
    } catch (const std::exception &) { /* Older Windows builds use the window list. */ }
    RoUninitialize();
    if (result.picker) return result;
  }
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

void capture_audio(const AudioSink &sink) {
  check(CoInitializeEx(nullptr, COINIT_MULTITHREADED), "Initialize system audio");
  struct Apartment { ~Apartment() { CoUninitialize(); } } apartment;
  Com<IMMDeviceEnumerator> enumerator;
  check(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, __uuidof(IMMDeviceEnumerator),
    reinterpret_cast<void **>(enumerator.put())), "Enumerate audio outputs");
  Com<IMMDevice> device;
  check(enumerator->GetDefaultAudioEndpoint(eRender, eConsole, device.put()), "Open default audio output");
  Com<IAudioClient> client;
  check(device->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, reinterpret_cast<void **>(client.put())), "Open loopback audio client");
  WAVEFORMATEXTENSIBLE format{};
  format.Format.wFormatTag = WAVE_FORMAT_EXTENSIBLE;
  format.Format.nChannels = 2; format.Format.nSamplesPerSec = 48000;
  format.Format.wBitsPerSample = 32; format.Format.nBlockAlign = 8; format.Format.nAvgBytesPerSec = 384000;
  format.Format.cbSize = sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX);
  format.Samples.wValidBitsPerSample = 32;
  format.dwChannelMask = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT;
  format.SubFormat = GUID{0x00000003, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71}};
  check(client->Initialize(AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    1000000, 0, &format.Format, nullptr), "Initialize 48 kHz stereo loopback");
  Com<IAudioCaptureClient> capture;
  check(client->GetService(__uuidof(IAudioCaptureClient), reinterpret_cast<void **>(capture.put())), "Open audio capture stream");
  check(client->Start(), "Start system audio capture");
  while (!stopped) {
    UINT32 count = 0;
    check(capture->GetNextPacketSize(&count), "Read audio packet size");
    if (!count) { std::this_thread::sleep_for(std::chrono::milliseconds(5)); continue; }
    BYTE *data;
    DWORD flags;
    check(capture->GetBuffer(&data, &count, &flags, nullptr, nullptr), "Read system audio");
    if (flags & AUDCLNT_BUFFERFLAGS_SILENT) {
      std::vector<float> silence(size_t(count) * 2, 0);
      sink(silence.data(), silence.size());
    } else sink(reinterpret_cast<float *>(data), size_t(count) * 2);
    check(capture->ReleaseBuffer(count), "Release audio packet");
  }
  client->Stop();
}
} // namespace local_capture
