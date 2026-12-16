# febeco-accel plugin C ABI, version 1

A Pro acceleration plugin is a shared library that Febeco loads at run time.
A new plugin can be dropped in without recompiling the host.

## Location and loading

- Windows: `plugins\febeco_accel_pro.dll`.
- Linux and other Unix targets: `plugins/libfebeco_accel_pro.so`.
- The host passes the `plugins` directory (normally next to the executable)
  to `resolve_accel`.
- Looked up **only** when the `pro_accel` toggle is on. When it is off, the
  directory is not touched.
- The library architecture must match the host process.
- On Windows, the host loads the DLL by absolute path with `LoadLibraryExW` and
  `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS`.
  Dependent DLLs (CUDA, TensorRT, ...) may sit next to the plugin. The working
  directory and `PATH` are not searched for them.
- On Unix, the host loads the library by absolute path with `dlopen` and
  `RTLD_NOW | RTLD_LOCAL`. The system dynamic linker resolves dependencies.
- Each resolve opens the library, queries it, and releases its reference using
  `FreeLibrary` or `dlclose`. The host caches libraries used for inference and
  encoding until `unload_inference_plugins` releases the cached references.
- Targets outside Windows and Unix use the fallback.

## Exports

All three are required, undecorated, with the C calling convention.

```c
#include <stdint.h>
#ifdef _WIN32
#define FEBECO_EXPORT __declspec(dllexport)
#else
#define FEBECO_EXPORT __attribute__((visibility("default")))
#endif

#ifdef __cplusplus
extern "C" {
#endif

FEBECO_EXPORT uint32_t    febeco_accel_abi_version(void);
FEBECO_EXPORT const char *febeco_accel_plugin_version(void);
FEBECO_EXPORT uint32_t    febeco_accel_select_profile(uint32_t tier);

#ifdef __cplusplus
}
#endif
```

### `febeco_accel_abi_version`

Returns `1` for the base ABI or `2` for the extensions below. The host calls
this first and releases the library on any other value without calling the other
exports. The signature of this function never changes.

### `febeco_accel_plugin_version`

Returns the plugin's own version, for display (for example `"2.3.0"`).

- NUL-terminated UTF-8, 1 to 128 bytes excluding the NUL.
- Static storage. The host copies it and never frees it.
- Null, empty, too long or non-UTF-8 makes the plugin incompatible.

### `febeco_accel_select_profile`

Takes the detected hardware tier and returns the profile the plugin will run.

| `tier` | `GpuTier`            |
|-------:|----------------------|
| 0      | `CpuOnly`            |
| 1      | `GenericGpuVulkan`   |
| 2      | `NvidiaCudaInt4`     |
| 3      | `NvidiaAdaFp8`       |
| 4      | `NvidiaBlackwellFp4` |

| Return | `active_backend` | `active_quant` |
|-------:|------------------|----------------|
| 0      | decline (host uses its fallback) | |
| 1      | `cpu-avx2`       | `q4`           |
| 2      | `vulkan-q4`      | `q4`           |
| 3      | `cuda-int4`      | `int4`         |
| 4      | `tensorrt-fp8`   | `fp8`          |
| 5      | `cuda-nvfp4`     | `nvfp4`        |

A plugin must return `0` for a tier it does not recognise or cannot serve, for
example when a driver or runtime is missing. The host treats unknown return
values like `0`. It does not check that the profile suits the tier.

## Rules for plugin authors

- Never let a C++ exception or Rust panic cross the boundary.
- Keep library initialization and these three functions fast and free of UI.
- Finish any threads or callbacks before returning from the query, because the
  host releases its library reference after the query.
- The host may call from any thread and may load the library more than once.

## Fallback

If the file is missing, fails to load, lacks an export, reports another ABI
version, or declines, the host reports `loaded: false` with:

| Tier            | `active_backend`     | `active_quant` |
|-----------------|----------------------|----------------|
| any NVIDIA tier | `cuda-int4-fallback` | `int4`         |
| generic Vulkan  | `vulkan-q4-fallback` | `q4`           |
| CPU only        | `cpu-avx2-fallback`  | `q4`           |

With the toggle off it reports `vanilla` / `none`.

The fallback cannot protect against a plugin that crashes or hangs inside its own
code.

## Trust

The plugin is native code with the full rights of the host, and the host does not
verify a signature. Only install plugins from a trusted source, in a directory that
untrusted users cannot write to.

## Changing the ABI

Changing a signature or the meaning of an existing code needs a new ABI version,
and so a new host. Adding a tier or profile code also needs a new host to take
effect; older hosts treat an unknown profile as a decline.


---

## ABI v2 Extension (Zero-Copy GPU Interop & Sub-15ms Inference)

Plugins returning `febeco_accel_abi_version() == 2` MUST keep all v1 exports (`febeco_accel_abi_version`, `febeco_accel_plugin_version`, `febeco_accel_select_profile`) AND MAY export the v2 zero-copy inference symbol:

```c
#include <stdint.h>

typedef struct FebecoProfTimingsC {
    double interop_ms;
    double infer_ms;
    double post_ms;
    double total_ms;
    uint32_t zero_copy;   // 1 = D3D11<->CUDA VRAM interop, 0 = host fallback
    uint32_t cuda_graph;  // 1 = CUDA graph replay active, 0 = disabled
} FebecoProfTimingsC;

// Flag bitmask for `profile_flags`:
//   bit 0 (1):  TF32
//   bit 1 (2):  FP8
//   bit 2 (4):  NVFP4
//   bit 3 (8):  CUDA Graph capture/replay
//   bit 4 (16): Direct IO
//   bit 5 (32): Pinned Host Memory
//
// Returns 0 on success, non-zero on error.
// Writes detected scene class (e.g. "mail_inbox", "video_player", "invoice_table", "general")
// as NUL-terminated UTF-8 into `out_scene` (up to `out_scene_cap` bytes).
int32_t febeco_accel_infer_gpu_handle(
    uint64_t shared_handle,
    uint32_t width,
    uint32_t height,
    uint32_t profile_flags,
    FebecoProfTimingsC* out_timings,
    char* out_scene,
    uint32_t out_scene_cap
);
```

### Environment Variables
- `FEBECO_PROF=1`: emit per-stage timings (`interop_ms`, `infer_ms`, `post_ms`, `total_ms`) to stderr.
- `FEBECO_NO_CUDA_GRAPH=1`: disable CUDA Graph replay for A/B latency comparison.

---

## Optional ABI v2.1 Export: Zero-Copy GPU Frame Encode & Dirty-Rect Diff

Plugins returning `febeco_accel_abi_version() == 2` MAY also export `febeco_accel_encode_gpu_frame` for sub-5ms GPU screenshot resize, Dirty-Rect frame diffing, and hardware JPEG/WebP encoding:

```c
typedef struct FebecoEncodeStatsC {
    double diff_ms;
    double resize_ms;
    double encode_ms;
    double total_ms;
    uint32_t out_width;
    uint32_t out_height;
    uint32_t unchanged;   // 1 = frame identical to previous hash/tile diff (0 bytes written)
    uint32_t used_gpu;    // 1 = GPU/nvJPEG/CUDA resize path, 0 = CPU fallback
} FebecoEncodeStatsC;

// format: 0 = JPEG (nvJPEG/GPU), 1 = WebP, 2 = PNG
// Returns 0 on success (bytes written to *out_size), non-zero on error.
int32_t febeco_accel_encode_gpu_frame(
    uint64_t shared_handle,
    uint32_t src_width,
    uint32_t src_height,
    uint32_t max_width,
    uint32_t format,
    uint32_t quality,
    uint32_t skip_if_unchanged,
    uint8_t* out_buf,
    uint32_t out_cap,
    uint32_t* out_size,
    FebecoEncodeStatsC* out_stats
);
```
