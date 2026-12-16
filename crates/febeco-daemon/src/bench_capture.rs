//! `febeco bench-capture`: times `febeco_accel::encode_gpu_frame` on a synthetic
//! web page held in a shared GPU texture.

use std::path::Path;
use std::time::Instant;

use febeco_accel::{encode_gpu_frame, unload_inference_plugins, ProEncodedFrame};
use febeco_contracts::{
    FebecoError, FebecoResult, GpuFrameHandle, ScreenshotFormat, ScreenshotOptions,
};
use serde::Serialize;

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const DXGI_FORMAT_B8G8R8A8_UNORM: u32 = 87;

#[derive(Debug, Serialize)]
pub struct Report {
    plugin_dir: String,
    iters: usize,
    source: Source,
    cases: Vec<Case>,
    /// Average wall time of a `skip_if_unchanged` call that hit the Dirty-Rect Diff.
    diff_skip_ms: f64,
}

#[derive(Debug, Serialize)]
struct Source {
    width: u32,
    height: u32,
    /// `synthetic_page`, or `black` if no shared texture could be created; byte
    /// sizes of a black frame say nothing about real pages.
    content: &'static str,
}

#[derive(Debug, Serialize)]
struct Case {
    name: &'static str,
    width: u32,
    height: u32,
    /// Wall time seen by the caller.
    avg_ms: f64,
    /// Total reported by the plugin.
    plugin_avg_ms: f64,
    bytes: usize,
    /// Against the full-size PNG; negative if larger. `null` for the skip case,
    /// which produces no image.
    size_reduction_vs_png_pct: Option<f64>,
    backend: String,
}

struct Measured {
    avg_ms: f64,
    plugin_avg_ms: f64,
    last: ProEncodedFrame,
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn reduction_pct(bytes: usize, png_bytes: usize) -> f64 {
    if png_bytes == 0 {
        return 0.0;
    }
    round3((1.0 - bytes as f64 / png_bytes as f64) * 100.0)
}

/// One untimed warm-up encode, then `iters` timed calls with `opts`.
fn measure(
    plugin_dir: &Path,
    frame: GpuFrameHandle,
    opts: ScreenshotOptions,
    iters: usize,
) -> FebecoResult<Measured> {
    let call = |opts: ScreenshotOptions| {
        encode_gpu_frame(true, plugin_dir, frame, opts).ok_or_else(|| {
            FebecoError::Internal(format!(
                "GPU frame encode failed ({:?}): needs an ABI v2.1 febeco_accel_pro.dll in {} that can open the source texture",
                opts.format,
                plugin_dir.display()
            ))
        })
    };
    // The warm-up also sets the diff reference that a skipping call compares to.
    let mut last = call(ScreenshotOptions {
        skip_if_unchanged: false,
        ..opts
    })?;
    let (mut wall, mut plugin) = (0.0, 0.0);
    for _ in 0..iters {
        let started = Instant::now();
        last = call(opts)?;
        wall += started.elapsed().as_secs_f64() * 1000.0;
        plugin += last.screenshot.elapsed_ms;
        if opts.skip_if_unchanged && !last.screenshot.unchanged {
            return Err(FebecoError::Internal(
                "Dirty-Rect Diff missed on an unchanged frame".into(),
            ));
        }
    }
    Ok(Measured {
        avg_ms: round3(wall / iters as f64),
        plugin_avg_ms: round3(plugin / iters as f64),
        last,
    })
}

fn case(name: &'static str, m: Measured, png_bytes: usize) -> Case {
    let shot = m.last.screenshot;
    Case {
        name,
        width: shot.width,
        height: shot.height,
        avg_ms: m.avg_ms,
        plugin_avg_ms: m.plugin_avg_ms,
        bytes: shot.bytes.len(),
        size_reduction_vs_png_pct: (!shot.unchanged)
            .then(|| reduction_pct(shot.bytes.len(), png_bytes)),
        backend: shot.backend,
    }
}

pub fn run(plugin_dir: &Path, iters: usize) -> FebecoResult<Report> {
    let texture = texture::SharedTexture::new(WIDTH, HEIGHT, &synthetic_page(WIDTH, HEIGHT));
    let frame = GpuFrameHandle {
        shared_handle: texture.as_ref().map_or(0, |t| t.handle()),
        width: WIDTH,
        height: HEIGHT,
        dxgi_format: DXGI_FORMAT_B8G8R8A8_UNORM,
        capture_ms: 0.0,
    };
    let jpeg = ScreenshotOptions {
        format: ScreenshotFormat::Jpeg,
        quality: 82,
        max_width: Some(1280),
        skip_if_unchanged: false,
    };
    let webp = ScreenshotOptions {
        format: ScreenshotFormat::Webp,
        ..jpeg
    };
    let png = ScreenshotOptions::default();
    let skip = ScreenshotOptions {
        skip_if_unchanged: true,
        ..jpeg
    };

    let result = (|| {
        let png = measure(plugin_dir, frame, png, iters)?;
        let png_bytes = png.last.screenshot.bytes.len();
        let jpeg = measure(plugin_dir, frame, jpeg, iters)?;
        let webp = measure(plugin_dir, frame, webp, iters)?;
        let skip = measure(plugin_dir, frame, skip, iters)?;
        let diff_skip_ms = skip.avg_ms;
        Ok(Report {
            plugin_dir: plugin_dir.display().to_string(),
            iters,
            source: Source {
                width: WIDTH,
                height: HEIGHT,
                content: if texture.is_some() {
                    "synthetic_page"
                } else {
                    "black"
                },
            },
            cases: vec![
                case("jpeg_q82_w1280", jpeg, png_bytes),
                case("webp_w1280", webp, png_bytes),
                case("png", png, png_bytes),
                case("jpeg_q82_w1280_dirty_diff_hit", skip, png_bytes),
            ],
            diff_skip_ms,
        })
    })();
    // The plugin must let go of the texture before it is released.
    unload_inference_plugins();
    result
}

/// BGRA pixels of a page-like picture: header, sidebar, lines of glyph-sized
/// marks and a gradient "photo". Deterministic, so runs are comparable.
fn synthetic_page(width: u32, height: u32) -> Vec<u32> {
    let mut pixels = Vec::with_capacity(width as usize * height as usize);
    for y in 0..height {
        for x in 0..width {
            let cell = (x / 3).wrapping_mul(0x9E37_79B1) ^ (y / 3).wrapping_mul(0x85EB_CA77);
            let ink = (cell ^ (cell >> 15)) & 3 == 0;
            let color = if y < height / 14 {
                0x0B0E18
            } else if x < width / 7 {
                0xEEF1F6
            } else if x > width * 2 / 3 && y > height / 6 && y < height / 2 {
                ((x * 255 / width) << 16) | ((y * 255 / height) << 8) | ((x ^ y) & 255)
            } else if y % 28 < 14 && x % 90 < 72 && ink {
                0x1F2430
            } else {
                0xFFFFFF
            };
            pixels.push(0xFF00_0000 | color);
        }
    }
    pixels
}

#[cfg(windows)]
mod texture {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    type Com = *mut c_void;

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);

    const IID_IDXGI_RESOURCE: Guid = Guid(
        0x035f_3ab4,
        0x482e,
        0x4e50,
        [0xb4, 0x1f, 0x8a, 0x7f, 0x8b, 0xd8, 0x96, 0x0b],
    );

    #[repr(C)]
    struct Texture2dDesc {
        width: u32,
        height: u32,
        mip_levels: u32,
        array_size: u32,
        format: u32,
        sample_count: u32,
        sample_quality: u32,
        usage: u32,
        bind_flags: u32,
        cpu_access_flags: u32,
        misc_flags: u32,
    }

    #[repr(C)]
    struct SubresourceData {
        mem: *const c_void,
        pitch: u32,
        slice_pitch: u32,
    }

    #[link(name = "d3d11")]
    extern "system" {
        fn D3D11CreateDevice(
            adapter: Com,
            driver_type: u32,
            software: *mut c_void,
            flags: u32,
            feature_levels: *const u32,
            feature_level_count: u32,
            sdk_version: u32,
            device: *mut Com,
            feature_level: *mut u32,
            context: *mut Com,
        ) -> i32;
    }

    const IID_IDXGI_FACTORY1: Guid = Guid(
        0x770a_ae78,
        0xf26f,
        0x4dba,
        [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
    );
    const VENDOR_NVIDIA: u32 = 0x10de;

    /// `DXGI_ADAPTER_DESC1`.
    #[repr(C)]
    struct AdapterDesc {
        description: [u16; 128],
        vendor_id: u32,
        device_id: u32,
        sub_sys_id: u32,
        revision: u32,
        video_memory: usize,
        system_memory: usize,
        shared_memory: usize,
        luid: [u32; 2],
        flags: u32,
    }

    #[link(name = "dxgi")]
    extern "system" {
        fn CreateDXGIFactory1(iid: *const Guid, factory: *mut Com) -> i32;
    }

    /// Method `index` of the vtable of the COM object `object`.
    unsafe fn method(object: Com, index: usize) -> *const c_void {
        *(*(object as *const *const *const c_void)).add(index)
    }

    /// An owned COM reference.
    struct Owned(Com);

    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: a live COM pointer; slot 2 is IUnknown::Release.
                unsafe {
                    let release: unsafe extern "system" fn(Com) -> u32 =
                        std::mem::transmute(method(self.0, 2));
                    release(self.0);
                }
            }
        }
    }

    /// The first NVIDIA adapter. The plugin opens shared textures on the CUDA
    /// device, which need not be the default adapter.
    fn nvidia_adapter() -> Option<Owned> {
        // SAFETY: the vtable slots are IDXGIFactory1::EnumAdapters1 and
        // IDXGIAdapter1::GetDesc1, and `AdapterDesc` matches dxgi.h.
        unsafe {
            let mut factory = Owned(null_mut());
            if CreateDXGIFactory1(&IID_IDXGI_FACTORY1, &mut factory.0) < 0 {
                return None;
            }
            let enumerate: unsafe extern "system" fn(Com, u32, *mut Com) -> i32 =
                std::mem::transmute(method(factory.0, 12));
            for index in 0.. {
                let mut adapter = Owned(null_mut());
                if enumerate(factory.0, index, &mut adapter.0) < 0 {
                    break;
                }
                let describe: unsafe extern "system" fn(Com, *mut AdapterDesc) -> i32 =
                    std::mem::transmute(method(adapter.0, 10));
                let mut desc: AdapterDesc = std::mem::zeroed();
                if describe(adapter.0, &mut desc) >= 0 && desc.vendor_id == VENDOR_NVIDIA {
                    return Some(adapter);
                }
            }
            None
        }
    }

    /// A BGRA D3D11 texture with a legacy shared handle, alive until dropped.
    pub struct SharedTexture {
        handle: u64,
        _texture: Owned,
        _context: Owned,
        _device: Owned,
    }

    impl SharedTexture {
        /// `None` if this machine has no usable D3D11 hardware device.
        pub fn new(width: u32, height: u32, pixels: &[u32]) -> Option<Self> {
            assert_eq!(pixels.len(), width as usize * height as usize);
            let desc = Texture2dDesc {
                width,
                height,
                mip_levels: 1,
                array_size: 1,
                format: super::DXGI_FORMAT_B8G8R8A8_UNORM,
                sample_count: 1,
                sample_quality: 0,
                usage: 0,
                bind_flags: 0x8 | 0x20, // shader resource, render target
                cpu_access_flags: 0,
                misc_flags: 0x2, // shared
            };
            let data = SubresourceData {
                mem: pixels.as_ptr().cast(),
                pitch: width * 4,
                slice_pitch: 0,
            };
            // SAFETY: the structs match d3d11.h, the vtable slots are those of
            // ID3D11Device, IUnknown, IDXGIResource and ID3D11DeviceContext, and
            // `pixels` covers the whole texture (asserted above).
            unsafe {
                let mut device = Owned(null_mut());
                let mut context = Owned(null_mut());
                let adapter = nvidia_adapter();
                // An explicit adapter needs driver type UNKNOWN (0), otherwise
                // HARDWARE (1). SDK version 7.
                let (adapter_ptr, driver_type) =
                    adapter.as_ref().map_or((null_mut(), 1), |a| (a.0, 0));
                if D3D11CreateDevice(
                    adapter_ptr,
                    driver_type,
                    null_mut(),
                    0,
                    null(),
                    0,
                    7,
                    &mut device.0,
                    null_mut(),
                    &mut context.0,
                ) < 0
                {
                    return None;
                }
                let create: unsafe extern "system" fn(
                    Com,
                    *const Texture2dDesc,
                    *const SubresourceData,
                    *mut Com,
                ) -> i32 = std::mem::transmute(method(device.0, 5));
                let mut texture = Owned(null_mut());
                if create(device.0, &desc, &data, &mut texture.0) < 0 {
                    return None;
                }
                let query: unsafe extern "system" fn(Com, *const Guid, *mut Com) -> i32 =
                    std::mem::transmute(method(texture.0, 0));
                let mut resource = Owned(null_mut());
                if query(texture.0, &IID_IDXGI_RESOURCE, &mut resource.0) < 0 {
                    return None;
                }
                let shared: unsafe extern "system" fn(Com, *mut *mut c_void) -> i32 =
                    std::mem::transmute(method(resource.0, 8));
                let mut handle = null_mut();
                if shared(resource.0, &mut handle) < 0 || handle.is_null() {
                    return None;
                }
                // Submit the initial data before another device reads it.
                let flush: unsafe extern "system" fn(Com) =
                    std::mem::transmute(method(context.0, 111));
                flush(context.0);
                Some(Self {
                    handle: handle as u64,
                    _texture: texture,
                    _context: context,
                    _device: device,
                })
            }
        }

        pub fn handle(&self) -> u64 {
            self.handle
        }
    }
}

#[cfg(not(windows))]
mod texture {
    pub struct SharedTexture;

    impl SharedTexture {
        pub fn new(_width: u32, _height: u32, _pixels: &[u32]) -> Option<Self> {
            None
        }

        pub fn handle(&self) -> u64 {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduction_is_relative_to_png() {
        assert_eq!(reduction_pct(25, 100), 75.0);
        assert_eq!(reduction_pct(150, 100), -50.0);
        assert_eq!(reduction_pct(10, 0), 0.0);
    }

    #[test]
    fn synthetic_page_is_not_a_flat_picture() {
        let pixels = synthetic_page(320, 180);
        assert_eq!(pixels.len(), 320 * 180);
        let colors: std::collections::HashSet<_> = pixels.iter().collect();
        assert!(colors.len() > 100);
    }

    #[test]
    fn missing_plugin_is_an_error() {
        let dir = std::env::temp_dir().join("febeco-bench-capture-no-such-plugin-dir");
        let error = run(&dir, 1).unwrap_err().to_string();
        assert!(error.contains("febeco_accel_pro.dll"), "{error}");
    }
}
