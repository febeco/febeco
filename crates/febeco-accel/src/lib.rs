//! Dynamic Pro acceleration plugin loader with graceful vanilla/CPU fallback.
//!
//! The C ABI that a plugin must implement is specified in `ABI.md`.

use std::path::Path;
use std::time::Instant;

pub use febeco_contracts::{
    AccelPluginInfo, AccelProfTimings, AccelProfileFlags, FebecoError, FebecoResult,
    GpuFrameHandle, GpuTier, HardwareProfile, ScreenshotFormat, ScreenshotOptions,
    ScreenshotResult,
};

mod plugin;

/// [`ScreenshotResult::backend`] of a frame the plugin resized on the GPU.
pub const ENCODE_BACKEND_GPU: &str = "accel-pro-gpu";

/// [`ScreenshotResult::backend`] of a frame the plugin resized on the CPU.
pub const ENCODE_BACKEND_CPU: &str = "accel-pro-cpu";

/// Largest frame side the encoder accepts.
const MAX_FRAME_SIDE: u32 = 16384;

/// Base plugin ABI version: backend selection only.
pub const ABI_VERSION: u32 = 1;

/// ABI version that may additionally export `febeco_accel_infer_gpu_handle`
/// and `febeco_accel_encode_gpu_frame`.
/// The host accepts plugins reporting either version.
pub const ABI_VERSION_V2: u32 = 2;

/// Scene reported when no plugin inference took place.
pub const FALLBACK_SCENE: &str = "general";

/// File name looked up inside the plugin directory.
#[cfg(windows)]
pub const PLUGIN_FILE_NAME: &str = "febeco_accel_pro.dll";

/// File name looked up inside the plugin directory.
#[cfg(not(windows))]
pub const PLUGIN_FILE_NAME: &str = "libfebeco_accel_pro.so";

/// Stable ABI code of a [`GpuTier`], as passed to `febeco_accel_select_profile`.
///
/// These numbers are part of the ABI and do not follow the Rust enum layout.
pub const fn tier_code(tier: GpuTier) -> u32 {
    match tier {
        GpuTier::CpuOnly => 0,
        GpuTier::GenericGpuVulkan => 1,
        GpuTier::NvidiaCudaInt4 => 2,
        GpuTier::NvidiaAdaFp8 => 3,
        GpuTier::NvidiaBlackwellFp4 => 4,
    }
}

/// Resolves the acceleration backend to use. Never fails.
///
/// `plugin_dir` is the `plugins` directory itself (normally next to the host executable).
///
/// * `pro_enabled == false`: vanilla. The file system is not touched.
/// * Plugin missing, invalid or incompatible: the free fallback for `hw.tier`.
/// * Otherwise: the profile the plugin selected, with `loaded: true`.
///
/// Enabling this runs native code from `plugin_dir` inside the host process, so
/// the directory must be as trusted as the executable itself.
pub fn resolve_accel(
    pro_enabled: bool,
    plugin_dir: &Path,
    hw: &HardwareProfile,
) -> AccelPluginInfo {
    if !pro_enabled {
        return info("vanilla", "none");
    }
    match plugin::probe(&plugin_dir.join(PLUGIN_FILE_NAME), tier_code(hw.tier)) {
        Ok(found) => AccelPluginInfo {
            loaded: true,
            plugin_path: Some(found.path),
            plugin_version: Some(found.version),
            ..info(found.backend, found.quant)
        },
        // The contract has no field for the reason; every failure degrades the same way.
        Err(_) => fallback(hw.tier),
    }
}

/// Outcome of one GPU frame inference.
#[derive(Debug, Clone, PartialEq)]
pub struct ProInferenceResult {
    /// Scene class from the plugin, or [`FALLBACK_SCENE`].
    pub scene: String,
    /// Stage timings from the plugin; all zero on fallback. `ax_overlap_ms` is
    /// measured by the host and only set by [`run_overlapped`].
    pub timings: AccelProfTimings,
    /// `true` only if the plugin ran the inference successfully.
    pub used_plugin: bool,
}

impl ProInferenceResult {
    fn fallback() -> Self {
        Self {
            scene: FALLBACK_SCENE.to_owned(),
            timings: AccelProfTimings::default(),
            used_plugin: false,
        }
    }
}

/// Runs inference on a shared GPU texture through an ABI v2 plugin.
///
/// Returns the fallback result, without failing, when Pro is disabled (the file
/// system is not touched), the plugin is missing or invalid, is ABI v1, lacks
/// the inference export, or reports an error.
///
/// Unlike [`resolve_accel`], a plugin that can infer stays loaded afterwards so
/// that its GPU state (CUDA graphs, model weights) survives between frames.
/// Calls into one plugin are serialised. See [`unload_inference_plugins`].
pub fn infer_gpu_frame(
    pro_enabled: bool,
    plugin_dir: &Path,
    frame: GpuFrameHandle,
    flags: AccelProfileFlags,
) -> ProInferenceResult {
    timed_inference(pro_enabled, plugin_dir, frame, flags).0
}

/// Like [`infer_gpu_frame`], with `cpu_work` (AXTree / context assembly) running
/// concurrently on the calling thread while inference runs on a scoped thread.
///
/// `timings.ax_overlap_ms` is the wall time during which both were running.
/// `cpu_work` always runs exactly once; a panic in it propagates to the caller.
pub fn run_overlapped<T, F>(
    pro_enabled: bool,
    plugin_dir: &Path,
    frame: GpuFrameHandle,
    flags: AccelProfileFlags,
    cpu_work: F,
) -> (ProInferenceResult, T)
where
    F: FnOnce() -> T,
{
    if !pro_enabled {
        return (ProInferenceResult::fallback(), cpu_work());
    }
    std::thread::scope(|scope| {
        let gpu = std::thread::Builder::new()
            .name("febeco-gpu-infer".to_owned())
            .spawn_scoped(scope, || {
                timed_inference(pro_enabled, plugin_dir, frame, flags)
            });
        let cpu_start = Instant::now();
        let value = cpu_work();
        let cpu_end = Instant::now();
        // A thread that failed to start or panicked degrades to the fallback.
        let (mut result, gpu_span) = gpu
            .ok()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_else(|| (ProInferenceResult::fallback(), None));
        if let Some((gpu_start, gpu_end)) = gpu_span {
            result.timings.ax_overlap_ms = gpu_end
                .min(cpu_end)
                .saturating_duration_since(gpu_start.max(cpu_start))
                .as_secs_f64()
                * 1000.0;
        }
        (result, value)
    })
}

/// A frame resized and encoded by the plugin.
#[derive(Debug, Clone)]
pub struct ProEncodedFrame {
    /// `bytes` is empty when `unchanged`. `elapsed_ms` is the plugin's total.
    pub screenshot: ScreenshotResult,
    pub diff_ms: f64,
    pub resize_ms: f64,
    pub encode_ms: f64,
    /// `true` if the plugin diffed and resized on the GPU.
    pub used_gpu: bool,
}

/// Downscales and encodes a shared GPU texture through the optional ABI v2.1
/// export `febeco_accel_encode_gpu_frame`.
///
/// Returns `None`, so that the caller can take its usual screenshot path, when
/// Pro is disabled (the file system is not touched), the plugin is missing or
/// invalid, is ABI v1, lacks the export, rejects the frame or fails.
///
/// With `opts.skip_if_unchanged`, `unchanged` means equal to the last frame the
/// plugin delivered with the same sizes and format. The plugin keeps that one
/// reference for the whole process, not one per tab or source, so a caller that
/// switches source must not skip. Unloading the plugin forgets it.
///
/// WebP output is lossless in the bundled plugin, so `quality` does not apply.
/// The plugin stays loaded, as for [`infer_gpu_frame`].
pub fn encode_gpu_frame(
    pro_enabled: bool,
    plugin_dir: &Path,
    frame: GpuFrameHandle,
    opts: ScreenshotOptions,
) -> Option<ProEncodedFrame> {
    let side = 1..=MAX_FRAME_SIDE;
    if !pro_enabled || !side.contains(&frame.width) || !side.contains(&frame.height) {
        return None;
    }
    let max_width = opts.max_width.unwrap_or(0);
    let request = plugin::EncodeRequest {
        max_width,
        format: format_code(opts.format),
        quality: u32::from(opts.quality.clamp(1, 100)),
        skip_if_unchanged: opts.skip_if_unchanged,
        capacity: encode_capacity(frame.width, frame.height, max_width),
    };
    let done = plugin::encode(&plugin_dir.join(PLUGIN_FILE_NAME), frame, request)?;
    let backend = if done.used_gpu {
        ENCODE_BACKEND_GPU
    } else {
        ENCODE_BACKEND_CPU
    };
    Some(ProEncodedFrame {
        screenshot: ScreenshotResult {
            bytes: done.bytes,
            mime_type: opts.format.mime_type().to_owned(),
            width: done.width,
            height: done.height,
            unchanged: done.unchanged,
            elapsed_ms: done.total_ms,
            backend: backend.to_owned(),
        },
        diff_ms: done.diff_ms,
        resize_ms: done.resize_ms,
        encode_ms: done.encode_ms,
        used_gpu: done.used_gpu,
    })
}

/// The `format` codes of `ABI.md`.
const fn format_code(format: ScreenshotFormat) -> u32 {
    match format {
        ScreenshotFormat::Jpeg => 0,
        ScreenshotFormat::Webp => 1,
        ScreenshotFormat::Png => 2,
    }
}

/// An output buffer no encoded frame of this size should outgrow: four bytes per
/// output pixel plus room for headers. `max_width == 0` means no limit.
fn encode_capacity(width: u32, height: u32, max_width: u32) -> u32 {
    let out_width = if max_width == 0 {
        width
    } else {
        // The plugin keeps each side above 1/4096 of the source.
        max_width.max(width.div_ceil(4096)).min(width)
    };
    let out_height = (u64::from(height) * u64::from(out_width))
        .div_ceil(u64::from(width))
        .max(u64::from(height.div_ceil(4096)));
    let bytes = u64::from(out_width) * out_height * 4 + 65_536;
    u32::try_from(bytes).unwrap_or(u32::MAX)
}

/// Releases the plugins kept loaded by inference and encoding, so that the
/// plugin file can be replaced. A call already in progress finishes first and then
/// unloads.
pub fn unload_inference_plugins() {
    plugin::unload_all();
}

/// Also returns when the plugin call started and ended, if it succeeded.
fn timed_inference(
    pro_enabled: bool,
    plugin_dir: &Path,
    frame: GpuFrameHandle,
    flags: AccelProfileFlags,
) -> (ProInferenceResult, Option<(Instant, Instant)>) {
    if pro_enabled {
        if let Some(done) =
            plugin::infer(&plugin_dir.join(PLUGIN_FILE_NAME), frame, flag_bits(flags))
        {
            let result = ProInferenceResult {
                scene: done.scene,
                timings: done.timings,
                used_plugin: true,
            };
            return (result, Some(done.span));
        }
    }
    (ProInferenceResult::fallback(), None)
}

/// The `profile_flags` bitmask of `ABI.md`.
fn flag_bits(flags: AccelProfileFlags) -> u32 {
    [
        flags.tf32,
        flags.fp8,
        flags.nvfp4,
        flags.cuda_graph,
        flags.direct_io,
        flags.pinned_io,
    ]
    .iter()
    .enumerate()
    .fold(0, |bits, (i, &on)| bits | (u32::from(on) << i))
}

fn info(backend: &str, quant: &str) -> AccelPluginInfo {
    AccelPluginInfo {
        loaded: false,
        plugin_path: None,
        plugin_version: None,
        active_backend: backend.to_owned(),
        active_quant: quant.to_owned(),
    }
}

fn fallback(tier: GpuTier) -> AccelPluginInfo {
    match tier {
        GpuTier::NvidiaBlackwellFp4 | GpuTier::NvidiaAdaFp8 | GpuTier::NvidiaCudaInt4 => {
            info("cuda-int4-fallback", "int4")
        }
        GpuTier::GenericGpuVulkan => info("vulkan-q4-fallback", "q4"),
        GpuTier::CpuOnly => info("cpu-avx2-fallback", "q4"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    const TIERS: [(GpuTier, &str, &str); 5] = [
        (GpuTier::NvidiaBlackwellFp4, "cuda-int4-fallback", "int4"),
        (GpuTier::NvidiaAdaFp8, "cuda-int4-fallback", "int4"),
        (GpuTier::NvidiaCudaInt4, "cuda-int4-fallback", "int4"),
        (GpuTier::GenericGpuVulkan, "vulkan-q4-fallback", "q4"),
        (GpuTier::CpuOnly, "cpu-avx2-fallback", "q4"),
    ];

    fn hw(tier: GpuTier) -> HardwareProfile {
        HardwareProfile {
            tier,
            ..HardwareProfile::default()
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("febeco-accel-unit-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn assert_unloaded(got: &AccelPluginInfo, backend: &str, quant: &str) {
        assert!(!got.loaded);
        assert_eq!(got.plugin_path, None);
        assert_eq!(got.plugin_version, None);
        assert_eq!(got.active_backend, backend);
        assert_eq!(got.active_quant, quant);
    }

    #[test]
    fn toggle_off_is_vanilla_even_with_a_plugin_file_present() {
        let dir = temp_dir("off");
        fs::write(dir.join(PLUGIN_FILE_NAME), b"not a library").unwrap();
        for (tier, ..) in TIERS {
            assert_unloaded(&resolve_accel(false, &dir, &hw(tier)), "vanilla", "none");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_plugin_falls_back_for_every_tier() {
        let dir = temp_dir("missing");
        for (tier, backend, quant) in TIERS {
            assert_unloaded(&resolve_accel(true, &dir, &hw(tier)), backend, quant);
            let absent = dir.join("no-such-dir");
            assert_unloaded(&resolve_accel(true, &absent, &hw(tier)), backend, quant);
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn invalid_plugin_file_falls_back() {
        for (name, bytes) in [
            ("empty", &b""[..]),
            ("text", b"not a library"),
            ("truncated-pe", b"MZ\x90\0\x03\0\0\0"),
        ] {
            let dir = temp_dir(name);
            fs::write(dir.join(PLUGIN_FILE_NAME), bytes).unwrap();
            for (tier, backend, quant) in TIERS {
                assert_unloaded(&resolve_accel(true, &dir, &hw(tier)), backend, quant);
            }
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn directory_in_place_of_plugin_falls_back() {
        let dir = temp_dir("dir");
        fs::create_dir(dir.join(PLUGIN_FILE_NAME)).unwrap();
        let got = resolve_accel(true, &dir, &hw(GpuTier::CpuOnly));
        assert_unloaded(&got, "cpu-avx2-fallback", "q4");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn flag_bits_are_frozen() {
        let off = AccelProfileFlags::default();
        assert_eq!(flag_bits(off), 0);
        for (flags, bit) in [
            (AccelProfileFlags { tf32: true, ..off }, 1),
            (AccelProfileFlags { fp8: true, ..off }, 2),
            (AccelProfileFlags { nvfp4: true, ..off }, 4),
            (
                AccelProfileFlags {
                    cuda_graph: true,
                    ..off
                },
                8,
            ),
            (
                AccelProfileFlags {
                    direct_io: true,
                    ..off
                },
                16,
            ),
            (
                AccelProfileFlags {
                    pinned_io: true,
                    ..off
                },
                32,
            ),
        ] {
            assert_eq!(flag_bits(flags), bit);
        }
    }

    #[test]
    fn inference_without_a_usable_plugin_falls_back_and_still_runs_cpu_work() {
        let dir = temp_dir("infer-fallback");
        fs::write(dir.join(PLUGIN_FILE_NAME), b"not a library").unwrap();
        let (frame, flags) = (GpuFrameHandle::default(), AccelProfileFlags::default());
        for (enabled, path) in [
            (false, dir.clone()),
            (true, dir.clone()),
            (true, dir.join("no")),
        ] {
            let direct = infer_gpu_frame(enabled, &path, frame, flags);
            assert_eq!(direct, ProInferenceResult::fallback());
            let (overlapped, value) = run_overlapped(enabled, &path, frame, flags, || 7);
            assert_eq!(overlapped, ProInferenceResult::fallback());
            assert_eq!(value, 7);
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn encode_format_codes_are_frozen() {
        assert_eq!(format_code(ScreenshotFormat::Jpeg), 0);
        assert_eq!(format_code(ScreenshotFormat::Webp), 1);
        assert_eq!(format_code(ScreenshotFormat::Png), 2);
    }

    #[test]
    fn encode_capacity_follows_the_output_size() {
        let cap = |w: u32, h: u32| w * h * 4 + 65_536;
        assert_eq!(encode_capacity(1920, 1080, 0), cap(1920, 1080));
        assert_eq!(encode_capacity(1920, 1080, 1280), cap(1280, 720));
        assert_eq!(encode_capacity(1920, 1080, 4000), cap(1920, 1080));
        assert_eq!(encode_capacity(1001, 563, 320), cap(320, 180));
        assert_eq!(encode_capacity(16384, 1, 1), cap(4, 1));
    }

    #[test]
    fn encoding_without_a_usable_plugin_returns_none() {
        let dir = temp_dir("encode-fallback");
        fs::write(dir.join(PLUGIN_FILE_NAME), b"not a library").unwrap();
        let frame = GpuFrameHandle {
            width: 64,
            height: 64,
            ..GpuFrameHandle::default()
        };
        let opts = ScreenshotOptions::default();
        for (enabled, path) in [
            (false, dir.clone()),
            (true, dir.clone()),
            (true, dir.join("no")),
        ] {
            assert!(encode_gpu_frame(enabled, &path, frame, opts).is_none());
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tier_codes_are_frozen() {
        assert_eq!(tier_code(GpuTier::CpuOnly), 0);
        assert_eq!(tier_code(GpuTier::GenericGpuVulkan), 1);
        assert_eq!(tier_code(GpuTier::NvidiaCudaInt4), 2);
        assert_eq!(tier_code(GpuTier::NvidiaAdaFp8), 3);
        assert_eq!(tier_code(GpuTier::NvidiaBlackwellFp4), 4);
    }
}
