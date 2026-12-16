// Hardware test for febeco_dxgi_capture.dll. Prints DXGI_CAPTURE_OK on success.
// Frames are checked through a second, independent D3D11 device; no pixel data
// is read back to the CPU. Pass --no-desktop on machines that cannot duplicate
// the desktop (service session, locked screen).
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include "dxgi_capture.hpp"

#include <windows.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <wrl/client.h>

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

using Microsoft::WRL::ComPtr;

#define CHECK(cond)                                                                \
    do {                                                                           \
        if (!(cond)) {                                                             \
            printf("DXGI_CAPTURE_FAIL line %d: %s\n", __LINE__, #cond);            \
            exit(1);                                                               \
        }                                                                          \
    } while (0)

namespace {

constexpr double kBudgetMs = 5.0;
constexpr int kIterations = 300;

// Opens the handle on a fresh device on the owning adapter and checks that the
// texture is a GPU-only surface matching the reported frame.
void VerifyShared(const FebecoDxgiFrame& f) {
    ComPtr<IDXGIFactory1> factory;
    CHECK(SUCCEEDED(CreateDXGIFactory1(IID_PPV_ARGS(&factory))));
    ComPtr<IDXGIFactory2> factory2;
    CHECK(SUCCEEDED(factory.As(&factory2)));

    const HANDLE handle = reinterpret_cast<HANDLE>(static_cast<uintptr_t>(f.shared_handle));
    LUID luid{};
    CHECK(SUCCEEDED(factory2->GetSharedResourceAdapterLuid(handle, &luid)));

    ComPtr<IDXGIAdapter1> adapter;
    DXGI_ADAPTER_DESC1 ad{};
    bool found = false;
    for (UINT i = 0; factory->EnumAdapters1(i, adapter.ReleaseAndGetAddressOf()) == S_OK; ++i) {
        CHECK(SUCCEEDED(adapter->GetDesc1(&ad)));
        if (memcmp(&ad.AdapterLuid, &luid, sizeof luid) == 0) {
            found = true;
            break;
        }
    }
    CHECK(found);
    CHECK(!(ad.Flags & DXGI_ADAPTER_FLAG_SOFTWARE));

    ComPtr<ID3D11Device> device;
    CHECK(SUCCEEDED(D3D11CreateDevice(adapter.Get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr, 0, nullptr, 0,
                                      D3D11_SDK_VERSION, &device, nullptr, nullptr)));
    ComPtr<ID3D11Texture2D> texture;
    CHECK(SUCCEEDED(device->OpenSharedResource(handle, IID_PPV_ARGS(&texture))));

    D3D11_TEXTURE2D_DESC d{};
    texture->GetDesc(&d);
    CHECK(d.Width == f.width && d.Height == f.height);
    CHECK(static_cast<uint32_t>(d.Format) == f.dxgi_format);
    CHECK(d.Usage == D3D11_USAGE_DEFAULT);
    CHECK(d.CPUAccessFlags == 0);
    CHECK(d.MiscFlags & D3D11_RESOURCE_MISC_SHARED);

    printf("  handle=0x%llX %ux%u format=%u adapter=\"%ls\" vendor=0x%04X opened_on_second_device=yes\n",
           static_cast<unsigned long long>(f.shared_handle), f.width, f.height, f.dxgi_format,
           ad.Description, ad.VendorId);
}

void Run(const char* name, uint32_t flags) {
    printf("[%s]\n", name);
    FebecoDxgiFrame f{};
    const int32_t rc = febeco_dxgi_acquire_frame(flags, &f);
    if (rc != FEBECO_DXGI_OK) printf("  acquire returned %d\n", rc);
    CHECK(rc == FEBECO_DXGI_OK);
    CHECK(f.shared_handle != 0 && f.width > 0 && f.height > 0);
    CHECK(f.dxgi_format == DXGI_FORMAT_B8G8R8A8_UNORM);
    VerifyShared(f);
    const uint64_t first = f.shared_handle;
    CHECK(febeco_dxgi_release_frame(&f) == FEBECO_DXGI_OK);
    CHECK(f.shared_handle == 0);

    // Steady state: released textures are reused and every frame meets budget.
    std::vector<double> ms;
    ms.reserve(kIterations);
    for (int i = 0; i < kIterations; ++i) {
        CHECK(febeco_dxgi_acquire_frame(flags, &f) == FEBECO_DXGI_OK);
        CHECK(f.shared_handle == first);
        ms.push_back(f.capture_ms);
        CHECK(febeco_dxgi_release_frame(&f) == FEBECO_DXGI_OK);
    }
    std::sort(ms.begin(), ms.end());
    printf("  frames=%d capture_ms median=%.3f p99=%.3f max=%.3f (budget %.1f)\n", kIterations,
           ms[ms.size() / 2], ms[ms.size() * 99 / 100], ms.back(), kBudgetMs);
    CHECK(ms.front() > 0.0);
    CHECK(ms.back() < kBudgetMs);
}

void TestPoolAndErrors() {
    printf("[pool and errors]\n");
    CHECK(febeco_dxgi_acquire_frame(0, nullptr) == FEBECO_DXGI_E_INVALID_ARG);
    CHECK(febeco_dxgi_release_frame(nullptr) == FEBECO_DXGI_E_INVALID_ARG);

    FebecoDxgiFrame f{};
    CHECK(febeco_dxgi_acquire_frame(0x80u, &f) == FEBECO_DXGI_E_INVALID_ARG);

    FebecoDxgiFrame held[FEBECO_DXGI_MAX_FRAMES] = {};
    for (int i = 0; i < FEBECO_DXGI_MAX_FRAMES; ++i) {
        CHECK(febeco_dxgi_acquire_frame(0, &held[i]) == FEBECO_DXGI_OK);
        for (int j = 0; j < i; ++j) CHECK(held[i].shared_handle != held[j].shared_handle);
    }
    CHECK(febeco_dxgi_acquire_frame(0, &f) == FEBECO_DXGI_E_POOL_EXHAUSTED);
    CHECK(f.shared_handle == 0);

    FebecoDxgiFrame copy = held[0];
    CHECK(febeco_dxgi_release_frame(&held[0]) == FEBECO_DXGI_OK);
    CHECK(febeco_dxgi_release_frame(&copy) == FEBECO_DXGI_E_UNKNOWN_FRAME);  // double release
    for (int i = 1; i < FEBECO_DXGI_MAX_FRAMES; ++i) {
        CHECK(febeco_dxgi_release_frame(&held[i]) == FEBECO_DXGI_OK);
    }

    febeco_dxgi_shutdown();
    CHECK(febeco_dxgi_acquire_frame(0, &f) == FEBECO_DXGI_OK);  // re-initialises
    CHECK(febeco_dxgi_release_frame(&f) == FEBECO_DXGI_OK);
    printf("  ok\n");
}

}  // namespace

int main(int argc, char** argv) {
    const bool desktop = !(argc > 1 && strcmp(argv[1], "--no-desktop") == 0);
    setvbuf(stdout, nullptr, _IONBF, 0);

    Run("shared texture", 0);
    if (desktop) {
        Run("desktop duplication", FEBECO_DXGI_CAPTURE_DESKTOP);
    } else {
        printf("[desktop duplication] SKIPPED (--no-desktop)\n");
    }
    TestPoolAndErrors();
    febeco_dxgi_shutdown();

    printf("DXGI_CAPTURE_OK\n");
    return 0;
}
