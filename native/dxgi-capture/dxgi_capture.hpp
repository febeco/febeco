// febeco_dxgi_capture.dll: D3D11/DXGI shared-texture frame bridge (C ABI).
//
// A frame is a GPU texture identified by a legacy DXGI shared handle
// (D3D11_RESOURCE_MISC_SHARED + IDXGIResource::GetSharedHandle). Pixels stay in
// VRAM; the library never maps a texture or creates a staging resource.
//
// Consuming a frame:
//   * Open it with ID3D11Device::OpenSharedResource on a device on the same
//     adapter (IDXGIFactory1::GetSharedResourceAdapterLuid finds that adapter).
//   * Do NOT CloseHandle() it: it is not an NT handle.
//   * The producer's GPU work has completed when acquire returns, and the
//     texture is not rewritten until the frame is released.
#pragma once

#include <stddef.h>
#include <stdint.h>

#if defined(FEBECO_DXGI_BUILD)
#define FEBECO_DXGI_API __declspec(dllexport)
#else
#define FEBECO_DXGI_API __declspec(dllimport)
#endif

extern "C" {

// Same layout as febeco_contracts::GpuFrameHandle (repr(C)).
typedef struct FebecoDxgiFrame {
    uint64_t shared_handle;
    uint32_t width;
    uint32_t height;
    uint32_t dxgi_format;  // DXGI_FORMAT value
    double capture_ms;     // time spent in this acquire, excluding one-time init
} FebecoDxgiFrame;

// acquire flags
// 0: a shared BGRA8 texture at primary-output size (1920x1080 if the adapter
//    drives no display), cleared on the GPU. No desktop access.
#define FEBECO_DXGI_CAPTURE_DESKTOP 1u  // latest desktop image of the primary output

// return codes
#define FEBECO_DXGI_OK 0
#define FEBECO_DXGI_E_INVALID_ARG (-1)
#define FEBECO_DXGI_E_NO_ADAPTER (-2)      // no hardware D3D11 adapter/device
#define FEBECO_DXGI_E_DUPLICATION (-3)     // desktop duplication unavailable
#define FEBECO_DXGI_E_NO_FRAME (-4)        // no desktop image delivered yet
#define FEBECO_DXGI_E_D3D (-5)             // D3D11 call failed or device removed
#define FEBECO_DXGI_E_GPU_TIMEOUT (-6)
#define FEBECO_DXGI_E_POOL_EXHAUSTED (-7)  // too many unreleased frames
#define FEBECO_DXGI_E_UNKNOWN_FRAME (-8)   // handle not currently acquired

#define FEBECO_DXGI_MAX_FRAMES 8

// Thread-safe. On failure *out_frame is zeroed.
FEBECO_DXGI_API int32_t febeco_dxgi_acquire_frame(uint32_t flags, FebecoDxgiFrame* out_frame);

// Returns the frame's texture to the pool and zeroes *frame.
FEBECO_DXGI_API int32_t febeco_dxgi_release_frame(FebecoDxgiFrame* frame);

// Destroys the device and all textures; every handle becomes invalid. Call this
// before FreeLibrary (DllMain deliberately does no D3D teardown).
FEBECO_DXGI_API void febeco_dxgi_shutdown(void);

}  // extern "C"

static_assert(sizeof(FebecoDxgiFrame) == 32, "FebecoDxgiFrame ABI");
static_assert(offsetof(FebecoDxgiFrame, capture_ms) == 24, "FebecoDxgiFrame ABI");
