#define FEBECO_DXGI_BUILD
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include "dxgi_capture.hpp"

#include <windows.h>
#include <d3d11_4.h>
#include <dxgi1_2.h>
#include <wrl/client.h>

#include <cstdio>
#include <cstdlib>
#include <mutex>

using Microsoft::WRL::ComPtr;

namespace {

constexpr UINT kVendorNvidia = 0x10DE;
constexpr DXGI_FORMAT kFormat = DXGI_FORMAT_B8G8R8A8_UNORM;
constexpr DWORD kGpuTimeoutMs = 100;
constexpr double kFirstFrameTimeoutMs = 500.0;

double NowMs() {
    static const double ms_per_tick = [] {
        LARGE_INTEGER f;
        QueryPerformanceFrequency(&f);
        return 1000.0 / static_cast<double>(f.QuadPart);
    }();
    LARGE_INTEGER t;
    QueryPerformanceCounter(&t);
    return static_cast<double>(t.QuadPart) * ms_per_tick;
}

bool ProfEnabled() {
    char v[4] = {};
    return GetEnvironmentVariableA("FEBECO_PROF", v, sizeof v) == 1 && v[0] == '1';
}

struct Slot {
    ComPtr<ID3D11Texture2D> texture;
    ComPtr<ID3D11RenderTargetView> rtv;
    uint64_t handle = 0;
    UINT width = 0;
    UINT height = 0;
    bool in_use = false;
};

struct State {
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    ComPtr<ID3D11DeviceContext4> context4;  // for Signal
    ComPtr<ID3D11Fence> fence;
    HANDLE fence_event = nullptr;
    UINT64 fence_value = 0;
    ComPtr<IDXGIOutput1> output;  // primary output of the chosen adapter, if any
    UINT width = 1920;
    UINT height = 1080;

    ComPtr<IDXGIOutputDuplication> duplication;
    ComPtr<ID3D11Texture2D> latest;  // last desktop image, VRAM only
    UINT latest_width = 0;
    UINT latest_height = 0;
    bool has_image = false;

    Slot slots[FEBECO_DXGI_MAX_FRAMES];

    ~State() {
        if (fence_event) CloseHandle(fence_event);
    }
};

std::mutex g_mutex;
State* g_state = nullptr;  // heap-allocated so nothing is torn down under loader lock

void DestroyState() {
    delete g_state;
    g_state = nullptr;
}

// Prefers NVIDIA (the CUDA consumer must share the adapter), then an adapter that
// drives a display, then the most VRAM. Software adapters are never used.
bool PickAdapter(ComPtr<IDXGIAdapter1>& best, ComPtr<IDXGIOutput1>& best_output) {
    ComPtr<IDXGIFactory1> factory;
    if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory)))) return false;

    unsigned long long best_score = 0;
    ComPtr<IDXGIAdapter1> adapter;
    for (UINT i = 0; factory->EnumAdapters1(i, adapter.ReleaseAndGetAddressOf()) == S_OK; ++i) {
        DXGI_ADAPTER_DESC1 desc{};
        if (FAILED(adapter->GetDesc1(&desc)) || (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE)) continue;

        // Primary output = the one whose desktop rectangle starts at (0,0).
        ComPtr<IDXGIOutput> chosen;
        ComPtr<IDXGIOutput> output;
        for (UINT j = 0; adapter->EnumOutputs(j, output.ReleaseAndGetAddressOf()) == S_OK; ++j) {
            DXGI_OUTPUT_DESC od{};
            if (FAILED(output->GetDesc(&od)) || !od.AttachedToDesktop) continue;
            const bool primary = od.DesktopCoordinates.left == 0 && od.DesktopCoordinates.top == 0;
            if (!chosen || primary) chosen = output;
        }

        const unsigned long long score = 1ull + (desc.VendorId == kVendorNvidia ? 1ull << 62 : 0) +
                                         (chosen ? 1ull << 61 : 0) + desc.DedicatedVideoMemory;
        if (score > best_score) {
            best_score = score;
            best = adapter;
            best_output.Reset();
            if (chosen) chosen.As(&best_output);
        }
    }
    return best != nullptr;
}

int32_t EnsureState() {
    if (g_state) {
        if (g_state->device->GetDeviceRemovedReason() == S_OK) return FEBECO_DXGI_OK;
        DestroyState();
    }
    const double t0 = NowMs();

    ComPtr<IDXGIAdapter1> adapter;
    ComPtr<IDXGIOutput1> output;
    if (!PickAdapter(adapter, output)) return FEBECO_DXGI_E_NO_ADAPTER;

    State* s = new State();
    const D3D_FEATURE_LEVEL levels[] = {D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0};
    HRESULT hr = D3D11CreateDevice(adapter.Get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr,
                                   D3D11_CREATE_DEVICE_BGRA_SUPPORT, levels, ARRAYSIZE(levels),
                                   D3D11_SDK_VERSION, &s->device, nullptr, &s->context);
    ComPtr<ID3D11Device5> device5;
    if (SUCCEEDED(hr)) hr = s->device.As(&device5);
    if (SUCCEEDED(hr)) hr = device5->CreateFence(0, D3D11_FENCE_FLAG_NONE, IID_PPV_ARGS(&s->fence));
    if (SUCCEEDED(hr)) hr = s->context.As(&s->context4);
    if (SUCCEEDED(hr)) {
        s->fence_event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        if (!s->fence_event) hr = E_FAIL;
    }
    if (FAILED(hr)) {
        delete s;
        return FEBECO_DXGI_E_NO_ADAPTER;
    }

    if (output) {
        DXGI_OUTPUT_DESC od{};
        if (SUCCEEDED(output->GetDesc(&od))) {
            s->width = static_cast<UINT>(od.DesktopCoordinates.right - od.DesktopCoordinates.left);
            s->height = static_cast<UINT>(od.DesktopCoordinates.bottom - od.DesktopCoordinates.top);
        }
    }
    s->output = output;
    g_state = s;

    if (ProfEnabled()) {
        DXGI_ADAPTER_DESC1 desc{};
        adapter->GetDesc1(&desc);
        fprintf(stderr, "[febeco-prof] dxgi init_ms=%.3f adapter=\"%ls\"\n", NowMs() - t0, desc.Description);
    }
    return FEBECO_DXGI_OK;
}

HRESULT CreateTexture(UINT width, UINT height, UINT misc, ComPtr<ID3D11Texture2D>& out) {
    D3D11_TEXTURE2D_DESC d{};
    d.Width = width;
    d.Height = height;
    d.MipLevels = 1;
    d.ArraySize = 1;
    d.Format = kFormat;
    d.SampleDesc.Count = 1;
    d.Usage = D3D11_USAGE_DEFAULT;
    d.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
    d.MiscFlags = misc;
    return g_state->device->CreateTexture2D(&d, nullptr, out.ReleaseAndGetAddressOf());
}

// Returns a free pool slot holding a shared texture of the requested size.
int32_t TakeSlot(UINT width, UINT height, Slot*& out) {
    Slot* spare = nullptr;
    for (Slot& s : g_state->slots) {
        if (s.in_use) continue;
        if (s.texture && s.width == width && s.height == height) {
            out = &s;
            return FEBECO_DXGI_OK;
        }
        if (!spare || !s.texture) spare = &s;
    }
    if (!spare) return FEBECO_DXGI_E_POOL_EXHAUSTED;

    *spare = Slot();
    Slot fresh;
    ComPtr<IDXGIResource> resource;
    HANDLE handle = nullptr;
    if (FAILED(CreateTexture(width, height, D3D11_RESOURCE_MISC_SHARED, fresh.texture)) ||
        FAILED(g_state->device->CreateRenderTargetView(fresh.texture.Get(), nullptr, &fresh.rtv)) ||
        FAILED(fresh.texture.As(&resource)) || FAILED(resource->GetSharedHandle(&handle)) || !handle) {
        return FEBECO_DXGI_E_D3D;
    }
    fresh.handle = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(handle));
    fresh.width = width;
    fresh.height = height;
    *spare = fresh;
    out = spare;
    return FEBECO_DXGI_OK;
}

void DropDuplication() {
    g_state->duplication.Reset();
    g_state->has_image = false;
}

// Creates the duplication if needed. Sets `created` when it did.
int32_t EnsureDuplication(bool& created) {
    created = false;
    if (g_state->duplication) return FEBECO_DXGI_OK;
    if (!g_state->output) {
        // Typical in session 0 (services) where no display is attached.
        if (ProfEnabled()) fprintf(stderr, "[febeco-prof] dxgi no desktop output on adapter\n");
        return FEBECO_DXGI_E_DUPLICATION;
    }
    const HRESULT hr = g_state->output->DuplicateOutput(g_state->device.Get(), &g_state->duplication);
    if (FAILED(hr)) {
        if (ProfEnabled()) fprintf(stderr, "[febeco-prof] dxgi DuplicateOutput hr=0x%08lX\n", hr);
        return FEBECO_DXGI_E_DUPLICATION;
    }
    created = true;
    return FEBECO_DXGI_OK;
}

// Pulls a new desktop image into `latest` if one is pending. Waits only while no
// image has been seen at all; a static screen reuses the previous one.
int32_t UpdateLatest() {
    const double deadline = NowMs() + kFirstFrameTimeoutMs;
    for (;;) {
        DXGI_OUTDUPL_FRAME_INFO info{};
        ComPtr<IDXGIResource> resource;
        const UINT wait_ms = g_state->has_image ? 0 : 16;
        HRESULT hr = g_state->duplication->AcquireNextFrame(wait_ms, &info, &resource);
        if (SUCCEEDED(hr)) {
            // LastPresentTime == 0 means only the mouse changed.
            if (info.LastPresentTime.QuadPart != 0) {
                ComPtr<ID3D11Texture2D> desktop;
                hr = resource.As(&desktop);
                if (SUCCEEDED(hr)) {
                    D3D11_TEXTURE2D_DESC d{};
                    desktop->GetDesc(&d);
                    if (!g_state->latest || g_state->latest_width != d.Width ||
                        g_state->latest_height != d.Height) {
                        hr = CreateTexture(d.Width, d.Height, 0, g_state->latest);
                        g_state->latest_width = d.Width;
                        g_state->latest_height = d.Height;
                    }
                }
                if (SUCCEEDED(hr)) {
                    g_state->context->CopyResource(g_state->latest.Get(), desktop.Get());
                    g_state->has_image = true;
                }
            }
            g_state->duplication->ReleaseFrame();
            if (FAILED(hr)) return FEBECO_DXGI_E_D3D;
        } else if (hr != DXGI_ERROR_WAIT_TIMEOUT) {
            DropDuplication();  // ACCESS_LOST: mode change, secure desktop, etc.
            return FEBECO_DXGI_E_DUPLICATION;
        }
        if (g_state->has_image) return FEBECO_DXGI_OK;
        if (NowMs() >= deadline) return FEBECO_DXGI_E_NO_FRAME;
    }
}

// Blocks until the GPU has executed everything submitted so far, so a consumer
// on another device sees complete pixels. Transfers no image data. Waits on an
// event: polling with a yield can lose a whole scheduler quantum.
int32_t WaitGpu() {
    const UINT64 value = ++g_state->fence_value;
    if (FAILED(g_state->context4->Signal(g_state->fence.Get(), value))) return FEBECO_DXGI_E_D3D;
    g_state->context->Flush();
    if (g_state->fence->GetCompletedValue() < value) {
        // The event is auto-reset; clear a signal left over from a timed-out wait.
        ResetEvent(g_state->fence_event);
        if (FAILED(g_state->fence->SetEventOnCompletion(value, g_state->fence_event))) return FEBECO_DXGI_E_D3D;
        if (WaitForSingleObject(g_state->fence_event, kGpuTimeoutMs) != WAIT_OBJECT_0) {
            return FEBECO_DXGI_E_GPU_TIMEOUT;
        }
    }
    return g_state->device->GetDeviceRemovedReason() == S_OK ? FEBECO_DXGI_OK : FEBECO_DXGI_E_D3D;
}

int32_t Acquire(uint32_t flags, FebecoDxgiFrame* out) {
    int32_t rc = EnsureState();
    if (rc != FEBECO_DXGI_OK) return rc;

    const bool desktop = (flags & FEBECO_DXGI_CAPTURE_DESKTOP) != 0;
    double init_done = NowMs();
    if (desktop) {
        // Duplication setup and the wait for its first image are one-time init
        // and stay out of capture_ms.
        bool created = false;
        rc = EnsureDuplication(created);
        if (rc != FEBECO_DXGI_OK) return rc;
        if (created || !g_state->has_image) {
            const double t = init_done;
            rc = UpdateLatest();
            if (rc != FEBECO_DXGI_OK) return rc;
            init_done = NowMs();
            if (ProfEnabled()) fprintf(stderr, "[febeco-prof] dxgi duplication_init_ms=%.3f\n", init_done - t);
        }
    }

    const double start = init_done;
    if (desktop) {
        rc = UpdateLatest();
        if (rc != FEBECO_DXGI_OK) return rc;
    }
    const double updated = NowMs();

    Slot* slot = nullptr;
    rc = TakeSlot(desktop ? g_state->latest_width : g_state->width,
                  desktop ? g_state->latest_height : g_state->height, slot);
    if (rc != FEBECO_DXGI_OK) return rc;
    if (desktop) {
        g_state->context->CopyResource(slot->texture.Get(), g_state->latest.Get());
    } else {
        const float color[4] = {0.0f, 0.0f, 0.0f, 1.0f};
        g_state->context->ClearRenderTargetView(slot->rtv.Get(), color);
    }
    const double submitted = NowMs();

    rc = WaitGpu();
    if (rc != FEBECO_DXGI_OK) return rc;
    const double end = NowMs();

    slot->in_use = true;
    out->shared_handle = slot->handle;
    out->width = slot->width;
    out->height = slot->height;
    out->dxgi_format = static_cast<uint32_t>(kFormat);
    out->capture_ms = end - start;

    if (ProfEnabled()) {
        fprintf(stderr,
                "[febeco-prof] dxgi %s duplication_ms=%.3f submit_ms=%.3f gpu_sync_ms=%.3f capture_ms=%.3f\n",
                desktop ? "desktop" : "clear", updated - start, submitted - updated, end - submitted,
                out->capture_ms);
    }
    return FEBECO_DXGI_OK;
}

}  // namespace

extern "C" int32_t febeco_dxgi_acquire_frame(uint32_t flags, FebecoDxgiFrame* out_frame) {
    if (!out_frame) return FEBECO_DXGI_E_INVALID_ARG;
    *out_frame = FebecoDxgiFrame{};
    if (flags & ~FEBECO_DXGI_CAPTURE_DESKTOP) return FEBECO_DXGI_E_INVALID_ARG;
    try {
        std::lock_guard<std::mutex> lock(g_mutex);
        return Acquire(flags, out_frame);
    } catch (...) {
        return FEBECO_DXGI_E_D3D;
    }
}

extern "C" int32_t febeco_dxgi_release_frame(FebecoDxgiFrame* frame) {
    if (!frame || !frame->shared_handle) return FEBECO_DXGI_E_INVALID_ARG;
    try {
        std::lock_guard<std::mutex> lock(g_mutex);
        if (g_state) {
            for (Slot& s : g_state->slots) {
                if (s.in_use && s.handle == frame->shared_handle) {
                    s.in_use = false;
                    *frame = FebecoDxgiFrame{};
                    return FEBECO_DXGI_OK;
                }
            }
        }
        return FEBECO_DXGI_E_UNKNOWN_FRAME;
    } catch (...) {
        return FEBECO_DXGI_E_D3D;
    }
}

extern "C" void febeco_dxgi_shutdown(void) {
    try {
        std::lock_guard<std::mutex> lock(g_mutex);
        DestroyState();
    } catch (...) {
    }
}
