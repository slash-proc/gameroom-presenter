// WinRT capture ABI declarations missing from MinGW's capture header.
// Interface IDs and vtable order follow Windows.Graphics.Capture metadata.
#pragma once
#include <inspectable.h>
#include <roapi.h>
#include <winstring.h>
namespace local_capture::wgc {
struct Size { INT32 width, height; };
struct Item;
struct Operation : IInspectable {
  virtual HRESULT STDMETHODCALLTYPE SetCompleted(IUnknown *) = 0;
  virtual HRESULT STDMETHODCALLTYPE Completed(IUnknown **) = 0;
  virtual HRESULT STDMETHODCALLTYPE Results(Item **) = 0;
};
struct AsyncInfo : IInspectable {
  virtual HRESULT STDMETHODCALLTYPE Id(UINT32 *) = 0;
  virtual HRESULT STDMETHODCALLTYPE Status(INT32 *) = 0;
  virtual HRESULT STDMETHODCALLTYPE Error(HRESULT *) = 0;
  virtual HRESULT STDMETHODCALLTYPE Cancel() = 0;
  virtual HRESULT STDMETHODCALLTYPE Close() = 0;
};
struct Picker : IInspectable { virtual HRESULT STDMETHODCALLTYPE Pick(Operation **) = 0; };
struct SessionStatics : IInspectable { virtual HRESULT STDMETHODCALLTYPE IsSupported(BYTE *) = 0; };
struct Session : IInspectable { virtual HRESULT STDMETHODCALLTYPE StartCapture() = 0; };
struct Session3 : IInspectable {
  virtual HRESULT STDMETHODCALLTYPE GetIsBorderRequired(BYTE *) = 0;
  virtual HRESULT STDMETHODCALLTYPE PutIsBorderRequired(BYTE) = 0;
};
struct Item : IInspectable {
  virtual HRESULT STDMETHODCALLTYPE DisplayName(HSTRING *) = 0;
  virtual HRESULT STDMETHODCALLTYPE ContentSize(Size *) = 0;
  virtual HRESULT STDMETHODCALLTYPE AddClosed(IUnknown *, INT64 *) = 0;
  virtual HRESULT STDMETHODCALLTYPE RemoveClosed(INT64) = 0;
};
struct Frame : IInspectable {
  virtual HRESULT STDMETHODCALLTYPE Surface(IInspectable **) = 0;
  virtual HRESULT STDMETHODCALLTYPE RelativeTime(INT64 *) = 0;
  virtual HRESULT STDMETHODCALLTYPE ContentSize(Size *) = 0;
};
struct Pool : IInspectable {
  virtual HRESULT STDMETHODCALLTYPE Recreate(IInspectable *, INT32, INT32, Size) = 0;
  virtual HRESULT STDMETHODCALLTYPE NextFrame(Frame **) = 0;
  virtual HRESULT STDMETHODCALLTYPE AddFrameArrived(IUnknown *, INT64 *) = 0;
  virtual HRESULT STDMETHODCALLTYPE RemoveFrameArrived(INT64) = 0;
  virtual HRESULT STDMETHODCALLTYPE CreateSession(Item *, Session **) = 0;
  virtual HRESULT STDMETHODCALLTYPE DispatcherQueue(IInspectable **) = 0;
};
struct PoolStatics : IInspectable { virtual HRESULT STDMETHODCALLTYPE CreateFreeThreaded(IInspectable *, INT32, INT32, Size, Pool **) = 0; };
struct ItemInterop : IUnknown {
  virtual HRESULT STDMETHODCALLTYPE CreateForWindow(HWND, REFIID, void **) = 0;
  virtual HRESULT STDMETHODCALLTYPE CreateForMonitor(HMONITOR, REFIID, void **) = 0;
};
struct DxgiAccess : IUnknown { virtual HRESULT STDMETHODCALLTYPE GetInterface(REFIID, void **) = 0; };
struct Closable : IInspectable { virtual HRESULT STDMETHODCALLTYPE Close() = 0; };
inline constexpr GUID item_id{0x79c3f95b,0x31f7,0x4ec2,{0xa4,0x64,0x63,0x2e,0xf5,0xd3,0x07,0x60}};
inline constexpr GUID interop_id{0x3628e81b,0x3cac,0x4c60,{0xb7,0xf4,0x23,0xce,0x0e,0x0c,0x33,0x56}};
inline constexpr GUID pool_statics_id{0x589b103f,0x6bbc,0x5df5,{0xa9,0x91,0x02,0xe2,0x8b,0x3b,0x66,0xd5}};
inline constexpr GUID dxgi_access_id{0xa9b3d012,0x3df2,0x4ee3,{0xb8,0xd1,0x86,0x95,0xf4,0x57,0xd3,0xc1}};
inline constexpr GUID closable_id{0x30d5a829,0x7fa4,0x4026,{0x83,0xbb,0xd7,0x5b,0xae,0x4e,0xa9,0x9e}};
inline constexpr GUID picker_id{0x5a1711b3,0xad79,0x4b4a,{0x93,0x36,0x13,0x18,0xfd,0xde,0x35,0x39}};
inline constexpr GUID async_info_id{0x00000036,0x0000,0x0000,{0xc0,0x00,0x00,0x00,0x00,0x00,0x00,0x46}};
inline constexpr GUID session_statics_id{0x2224a540,0x5974,0x49aa,{0xb2,0x32,0x08,0x82,0x53,0x6f,0x4c,0xb5}};
inline constexpr GUID session3_id{0xf2cdd966,0x22ae,0x5ea1,{0x95,0x96,0x3a,0x28,0x93,0x44,0xc3,0xbe}};
// TypedEventHandler<GraphicsCaptureItem, IInspectable>, generated from its WinRT signature.
inline constexpr GUID closed_handler_id{0xe9c610c0,0xa68c,0x5bd9,{0x80,0x21,0x85,0x89,0x34,0x6e,0xee,0xe2}};
inline constexpr GUID agile_id{0x94ea2b94,0xe9cc,0x49e0,{0xc0,0xff,0xee,0x64,0xca,0x8f,0x5b,0x90}};
} // namespace
extern "C" HRESULT WINAPI CreateDirect3D11DeviceFromDXGIDevice(IDXGIDevice *, IInspectable **);
