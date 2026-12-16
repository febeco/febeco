//! Loads real dynamic libraries, built here with `rustc`, to exercise the C ABI end to end.
#![cfg(any(windows, unix))]

use febeco_accel::{
    encode_gpu_frame, infer_gpu_frame, resolve_accel, run_overlapped, unload_inference_plugins,
    AccelProfTimings, AccelProfileFlags, GpuFrameHandle, GpuTier, HardwareProfile,
    ProInferenceResult, ScreenshotFormat, ScreenshotOptions, ENCODE_BACKEND_CPU,
    ENCODE_BACKEND_GPU, FALLBACK_SCENE, PLUGIN_FILE_NAME,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const ABI_OK: &str = "#[no_mangle] pub extern \"C\" fn febeco_accel_abi_version() -> u32 { 1 }\n";
const VERSION_OK: &str = "#[no_mangle] pub extern \"C\" fn febeco_accel_plugin_version() \
     -> *const std::ffi::c_char { b\"9.8.7\\0\".as_ptr().cast() }\n";
/// Picks the matching profile per tier code, so the argument is verified too.
const SELECT_OK: &str = "#[no_mangle] pub extern \"C\" fn febeco_accel_select_profile(t: u32) \
     -> u32 { if t <= 4 { t + 1 } else { 0 } }\n";

const ABI_V2: &str = "#[no_mangle] pub extern \"C\" fn febeco_accel_abi_version() -> u32 { 2 }\n";
/// Echoes its arguments into the scene. `height` is a sleep in milliseconds and
/// `width` selects a misbehaviour.
const INFER_V2: &str = r#"
#[repr(C)]
pub struct Timings { interop: f64, infer: f64, post: f64, total: f64, zero_copy: u32, graph: u32 }

#[no_mangle]
pub unsafe extern "C" fn febeco_accel_infer_gpu_handle(
    handle: u64, width: u32, height: u32, flags: u32,
    timings: *mut Timings, scene: *mut u8, cap: u32,
) -> i32 {
    std::thread::sleep(std::time::Duration::from_millis(height.into()));
    let total = if width == 4 { f64::NAN } else { 3.5 };
    *timings = Timings { interop: 0.5, infer: 2.0, post: 1.0, total, zero_copy: 1, graph: (flags >> 3) & 1 };
    let text = format!("{handle}:{width}:{height}:{flags}\0").into_bytes();
    let out = std::slice::from_raw_parts_mut(scene, cap as usize);
    match width {
        1 => return -1,
        2 => out.fill(b'x'),
        3 => out[..3].copy_from_slice(&[0xff, 0xfe, 0]),
        5 => out[0] = 0,
        _ => out[..text.len()].copy_from_slice(&text),
    }
    0
}
"#;

/// Writes its arguments as text into the output. `src_width` selects a
/// misbehaviour.
const ENCODE_V21: &str = r#"
#[repr(C)]
pub struct Stats { diff: f64, resize: f64, encode: f64, total: f64, w: u32, h: u32, unchanged: u32, gpu: u32 }

#[no_mangle]
pub unsafe extern "C" fn febeco_accel_encode_gpu_frame(
    handle: u64, width: u32, height: u32, max_width: u32, format: u32, quality: u32, skip: u32,
    out: *mut u8, cap: u32, size: *mut u32, stats: *mut Stats,
) -> i32 {
    let text = format!("{handle}:{width}:{height}:{max_width}:{format}:{quality}:{skip}:{cap}");
    let unchanged = u32::from(width == 7 || (width == 1920 && skip == 1));
    *stats = Stats {
        diff: 0.25, resize: 0.5, encode: 1.0, total: if width == 4 { f64::NAN } else { 2.0 },
        w: if width == 5 { 0 } else { 1280 }, h: 720, unchanged, gpu: u32::from(width != 6),
    };
    *size = match width {
        _ if unchanged == 1 => 0,
        2 => cap + 1,
        3 => 0,
        _ => {
            std::slice::from_raw_parts_mut(out, text.len()).copy_from_slice(text.as_bytes());
            text.len() as u32
        }
    };
    if width == 1 { 7 } else { 0 }
}
"#;

/// Inference and encoding cache libraries. Tests using the process-wide cache
/// take turns because `unload_inference_plugins` clears it.
static INFERENCE: Mutex<()> = Mutex::new(());

fn inference_lock() -> MutexGuard<'static, ()> {
    INFERENCE.lock().unwrap_or_else(|e| e.into_inner())
}

fn build_v2(name: &str) -> PathBuf {
    build(name, &[ABI_V2, VERSION_OK, SELECT_OK, INFER_V2].concat())
}

fn frame(width: u32, sleep_ms: u32) -> GpuFrameHandle {
    GpuFrameHandle {
        shared_handle: 0xFEDC_BA98_7654_3210,
        width,
        height: sleep_ms,
        ..GpuFrameHandle::default()
    }
}

fn assert_fallback(got: &ProInferenceResult, context: &str) {
    assert!(!got.used_plugin, "{context}");
    assert_eq!(got.scene, FALLBACK_SCENE, "{context}");
    assert_eq!(got.timings, AccelProfTimings::default(), "{context}");
}

fn remove(dir: &Path) {
    unload_inference_plugins();
    fs::remove_dir_all(dir).unwrap();
}

/// Compiles `source` into a plugin library and returns its directory.
///
/// The caller removes the directory once done.
fn build(name: &str, source: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("febeco-accel-abi-{}-{name}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("plugin.rs");
    fs::write(&src, source).unwrap();
    let status = Command::new("rustc")
        .args(["--edition", "2021", "--crate-type", "cdylib", "-o"])
        .arg(dir.join(PLUGIN_FILE_NAME))
        .arg(&src)
        .status()
        .expect("rustc must be on PATH");
    assert!(status.success());
    dir
}

fn hw(tier: GpuTier) -> HardwareProfile {
    HardwareProfile {
        tier,
        ..HardwareProfile::default()
    }
}

#[test]
fn compatible_plugin_loads_and_selects_per_tier() {
    let dir = build("ok", &[ABI_OK, VERSION_OK, SELECT_OK].concat());
    for (tier, backend, quant) in [
        (GpuTier::CpuOnly, "cpu-avx2", "q4"),
        (GpuTier::GenericGpuVulkan, "vulkan-q4", "q4"),
        (GpuTier::NvidiaCudaInt4, "cuda-int4", "int4"),
        (GpuTier::NvidiaAdaFp8, "tensorrt-fp8", "fp8"),
        (GpuTier::NvidiaBlackwellFp4, "cuda-nvfp4", "nvfp4"),
    ] {
        let got = resolve_accel(true, &dir, &hw(tier));
        assert!(got.loaded);
        assert_eq!(got.plugin_path, Some(dir.join(PLUGIN_FILE_NAME)));
        assert_eq!(got.plugin_version.as_deref(), Some("9.8.7"));
        assert_eq!(got.active_backend, backend);
        assert_eq!(got.active_quant, quant);
    }
    assert!(!resolve_accel(false, &dir, &hw(GpuTier::CpuOnly)).loaded);
    // On Windows this also checks that probing released the DLL.
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn incompatible_plugins_fall_back() {
    let abi_0 = ABI_OK.replace("{ 1 }", "{ 0 }");
    let abi_3 = ABI_OK.replace("{ 1 }", "{ 3 }");
    let null_version = VERSION_OK.replace("b\"9.8.7\\0\".as_ptr().cast()", "std::ptr::null()");
    let declines = SELECT_OK.replace("t + 1", "0");
    let unknown = SELECT_OK.replace("t + 1", "t + 1000");
    for (name, source) in [
        ("no-exports", String::new()),
        ("abi-zero", [&abi_0, VERSION_OK, SELECT_OK].concat()),
        ("abi-future", [&abi_3, VERSION_OK, SELECT_OK].concat()),
        ("no-version", [ABI_OK, SELECT_OK].concat()),
        ("no-select", [ABI_OK, VERSION_OK].concat()),
        ("null-version", [ABI_OK, &null_version, SELECT_OK].concat()),
        ("declines", [ABI_OK, VERSION_OK, &declines].concat()),
        ("unknown-id", [ABI_OK, VERSION_OK, &unknown].concat()),
    ] {
        let dir = build(name, &source);
        let got = resolve_accel(true, &dir, &hw(GpuTier::NvidiaAdaFp8));
        assert!(!got.loaded, "{name}");
        assert_eq!(got.plugin_path, None, "{name}");
        assert_eq!(got.active_backend, "cuda-int4-fallback", "{name}");
        fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn v2_plugin_resolves_like_v1_with_or_without_inference() {
    for (name, extra) in [("v2-full", INFER_V2), ("v2-select-only", "")] {
        let dir = build(name, &[ABI_V2, VERSION_OK, SELECT_OK, extra].concat());
        let got = resolve_accel(true, &dir, &hw(GpuTier::NvidiaAdaFp8));
        assert!(got.loaded, "{name}");
        assert_eq!(got.active_backend, "tensorrt-fp8", "{name}");
        // Resolving does not keep the library loaded.
        fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn v2_inference_passes_the_handle_and_reports_timings() {
    let _turn = inference_lock();
    let dir = build_v2("infer");
    let flags = AccelProfileFlags {
        tf32: true,
        cuda_graph: true,
        pinned_io: true,
        ..AccelProfileFlags::default()
    };
    // Twice: the second call goes through the cached module.
    for _ in 0..2 {
        let got = infer_gpu_frame(true, &dir, frame(1920, 0), flags);
        assert!(got.used_plugin);
        assert_eq!(got.scene, "18364758544493064720:1920:0:41");
        assert_eq!(
            got.timings,
            AccelProfTimings {
                interop_ms: 0.5,
                infer_ms: 2.0,
                post_ms: 1.0,
                ax_overlap_ms: 0.0,
                total_ms: 3.5,
                zero_copy: true,
                cuda_graph: true,
            }
        );
    }
    let nan = infer_gpu_frame(true, &dir, frame(4, 0), flags);
    assert!(nan.used_plugin);
    assert_eq!(nan.timings.total_ms, 0.0);
    // The toggle wins over an already loaded plugin.
    assert_fallback(&infer_gpu_frame(false, &dir, frame(1920, 0), flags), "off");
    remove(&dir);
    assert_fallback(
        &infer_gpu_frame(true, &dir, frame(1920, 0), flags),
        "after unload and removal",
    );
}

#[test]
fn plugin_errors_and_bad_output_fall_back() {
    let _turn = inference_lock();
    let dir = build_v2("infer-errors");
    let flags = AccelProfileFlags::default();
    for (width, case) in [
        (1, "error status"),
        (2, "unterminated scene"),
        (3, "non-utf8 scene"),
        (5, "empty scene"),
    ] {
        assert_fallback(&infer_gpu_frame(true, &dir, frame(width, 0), flags), case);
    }
    assert!(infer_gpu_frame(true, &dir, frame(1920, 0), flags).used_plugin);
    remove(&dir);
}

#[test]
fn v1_and_export_less_v2_plugins_cannot_infer() {
    let _turn = inference_lock();
    let flags = AccelProfileFlags::default();
    for (name, abi, extra) in [
        // A v1 plugin is not asked for the v2 symbol even if it has one.
        ("infer-v1", ABI_OK, INFER_V2),
        ("infer-v2-no-export", ABI_V2, ""),
    ] {
        let dir = build(name, &[abi, VERSION_OK, SELECT_OK, extra].concat());
        assert_fallback(&infer_gpu_frame(true, &dir, frame(1920, 0), flags), name);
        let (got, value) = run_overlapped(true, &dir, frame(1920, 0), flags, || name.len());
        assert_fallback(&got, name);
        assert_eq!(value, name.len());
        assert!(resolve_accel(true, &dir, &hw(GpuTier::CpuOnly)).loaded);
        // The host did not cache a reference to the library.
        fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn a_plugin_dropped_in_after_a_miss_is_picked_up() {
    let _turn = inference_lock();
    let built = build_v2("late-source");
    let dir = built.join("plugins");
    fs::create_dir_all(&dir).unwrap();
    let flags = AccelProfileFlags::default();
    assert_fallback(
        &infer_gpu_frame(true, &dir, frame(1920, 0), flags),
        "before",
    );
    fs::copy(built.join(PLUGIN_FILE_NAME), dir.join(PLUGIN_FILE_NAME)).unwrap();
    assert!(infer_gpu_frame(true, &dir, frame(1920, 0), flags).used_plugin);
    remove(&built);
}

#[test]
fn gpu_inference_overlaps_cpu_work() {
    let _turn = inference_lock();
    let dir = build_v2("overlap");
    let flags = AccelProfileFlags::default();
    // Load first, so that first-load cost is not part of the measurement.
    assert!(infer_gpu_frame(true, &dir, frame(1920, 0), flags).used_plugin);

    let caller = std::thread::current().id();
    let started = Instant::now();
    let (got, cpu_thread) = run_overlapped(true, &dir, frame(1920, 400), flags, || {
        std::thread::sleep(Duration::from_millis(400));
        std::thread::current().id()
    });
    let wall = started.elapsed();

    assert!(got.used_plugin);
    assert_eq!(cpu_thread, caller);
    let overlap = got.timings.ax_overlap_ms;
    assert!(overlap >= 200.0, "overlap {overlap} ms");
    assert!(wall < Duration::from_millis(750), "serialised: {wall:?}");
    assert!(overlap <= wall.as_secs_f64() * 1000.0);

    // Overlap is bounded by the shorter side.
    let (got, ()) = run_overlapped(true, &dir, frame(1920, 300), flags, || {});
    assert!(got.used_plugin);
    assert!(got.timings.ax_overlap_ms < 150.0);
    remove(&dir);
}

fn source(width: u32) -> GpuFrameHandle {
    GpuFrameHandle {
        shared_handle: 42,
        width,
        height: 1080,
        ..GpuFrameHandle::default()
    }
}

fn jpeg(skip_if_unchanged: bool) -> ScreenshotOptions {
    ScreenshotOptions {
        format: ScreenshotFormat::Jpeg,
        quality: 70,
        max_width: Some(1280),
        skip_if_unchanged,
    }
}

#[test]
fn v21_encode_passes_arguments_and_returns_the_frame() {
    let _turn = inference_lock();
    // No inference export: each optional symbol works without the other.
    let dir = build(
        "encode",
        &[ABI_V2, VERSION_OK, SELECT_OK, ENCODE_V21].concat(),
    );
    let got = encode_gpu_frame(true, &dir, source(2560), jpeg(false)).unwrap();
    let capacity = 1280 * 540 * 4 + 65_536;
    assert_eq!(
        String::from_utf8(got.screenshot.bytes).unwrap(),
        format!("42:2560:1080:1280:0:70:0:{capacity}")
    );
    assert_eq!(got.screenshot.mime_type, "image/jpeg");
    assert_eq!((got.screenshot.width, got.screenshot.height), (1280, 720));
    assert!(!got.screenshot.unchanged);
    assert_eq!(got.screenshot.elapsed_ms, 2.0);
    assert_eq!(got.screenshot.backend, ENCODE_BACKEND_GPU);
    assert!(got.used_gpu);
    assert_eq!(
        (got.diff_ms, got.resize_ms, got.encode_ms),
        (0.25, 0.5, 1.0)
    );

    let cpu = encode_gpu_frame(true, &dir, source(6), jpeg(false)).unwrap();
    assert_eq!(cpu.screenshot.backend, ENCODE_BACKEND_CPU);
    let nan = encode_gpu_frame(true, &dir, source(4), jpeg(false)).unwrap();
    assert_eq!(nan.screenshot.elapsed_ms, 0.0);
    let same = encode_gpu_frame(true, &dir, source(1920), jpeg(true)).unwrap();
    assert!(same.screenshot.unchanged && same.screenshot.bytes.is_empty());

    assert!(!infer_gpu_frame(true, &dir, frame(1920, 0), AccelProfileFlags::default()).used_plugin);
    assert!(encode_gpu_frame(false, &dir, source(2560), jpeg(false)).is_none());
    remove(&dir);
}

#[test]
fn encode_errors_and_bad_output_return_none() {
    let _turn = inference_lock();
    let dir = build(
        "encode-errors",
        &[ABI_V2, VERSION_OK, SELECT_OK, ENCODE_V21].concat(),
    );
    for (width, case) in [
        (0, "zero width"),
        (20_000, "too wide"),
        (1, "error status"),
        (2, "size over capacity"),
        (3, "changed but empty"),
        (5, "no output size"),
        (7, "unchanged without being asked"),
    ] {
        assert!(
            encode_gpu_frame(true, &dir, source(width), jpeg(false)).is_none(),
            "{case}"
        );
    }
    assert!(encode_gpu_frame(true, &dir, source(2560), jpeg(false)).is_some());
    remove(&dir);
}

#[test]
fn plugins_without_the_encode_export_return_none() {
    let _turn = inference_lock();
    for (name, abi, extra) in [
        ("encode-v1", ABI_OK, ENCODE_V21),
        ("encode-absent", ABI_V2, ""),
    ] {
        let dir = build(name, &[abi, VERSION_OK, SELECT_OK, extra].concat());
        assert!(
            encode_gpu_frame(true, &dir, source(2560), jpeg(false)).is_none(),
            "{name}"
        );
        // The host did not cache a reference to the library.
        fs::remove_dir_all(&dir).unwrap();
    }
    // An inference-only plugin stays usable after an encode attempt.
    let dir = build_v2("encode-infer-only");
    assert!(encode_gpu_frame(true, &dir, source(2560), jpeg(false)).is_none());
    assert!(infer_gpu_frame(true, &dir, frame(1920, 0), AccelProfileFlags::default()).used_plugin);
    remove(&dir);
}

/// Runs against a built plugin in `native/accel-pro` when present.
/// Handle 0 is a black frame for this plugin.
#[test]
fn real_plugin_encodes_and_diffs_a_black_frame() {
    let _turn = inference_lock();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/accel-pro");
    if !dir.join(PLUGIN_FILE_NAME).is_file() {
        eprintln!("skipped: {} is not built", PLUGIN_FILE_NAME);
        return;
    }
    let black = GpuFrameHandle {
        width: 1920,
        height: 1080,
        ..GpuFrameHandle::default()
    };
    for (format, magic) in [
        (ScreenshotFormat::Jpeg, &b"\xFF\xD8\xFF"[..]),
        (ScreenshotFormat::Webp, b"RIFF"),
        (ScreenshotFormat::Png, b"\x89PNG"),
    ] {
        let opts = ScreenshotOptions {
            format,
            ..jpeg(true)
        };
        let first = encode_gpu_frame(true, &dir, black, opts).unwrap();
        assert!(first.screenshot.bytes.starts_with(magic), "{format:?}");
        assert_eq!(
            (first.screenshot.width, first.screenshot.height),
            (1280, 720)
        );
        let again = encode_gpu_frame(true, &dir, black, opts).unwrap();
        assert!(again.screenshot.unchanged, "{format:?}");
        assert!(again.screenshot.bytes.is_empty());
        eprintln!(
            "{format:?}: {} bytes, {:.3} ms, unchanged {:.3} ms, {}",
            first.screenshot.bytes.len(),
            first.screenshot.elapsed_ms,
            again.screenshot.elapsed_ms,
            first.screenshot.backend
        );
    }
    unload_inference_plugins();
}
