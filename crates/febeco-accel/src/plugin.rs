//! Loads a dynamic plugin over the C ABI described in `ABI.md`.

use std::path::{Path, PathBuf};
use std::time::Instant;

use febeco_contracts::{AccelProfTimings, GpuFrameHandle};

/// What a compatible plugin reported.
pub(crate) struct Probed {
    pub path: PathBuf,
    pub version: String,
    pub backend: &'static str,
    pub quant: &'static str,
}

/// A successful `febeco_accel_infer_gpu_handle` call.
pub(crate) struct Inferred {
    pub scene: String,
    pub timings: AccelProfTimings,
    /// When the plugin call started and ended.
    pub span: (Instant, Instant),
}

/// Arguments of one `febeco_accel_encode_gpu_frame` call.
#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
#[derive(Clone, Copy)]
pub(crate) struct EncodeRequest {
    pub max_width: u32,
    pub format: u32,
    pub quality: u32,
    pub skip_if_unchanged: bool,
    /// Size of the output buffer to offer the plugin.
    pub capacity: u32,
}

/// A successful `febeco_accel_encode_gpu_frame` call.
pub(crate) struct Encoded {
    /// Empty when `unchanged`.
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub unchanged: bool,
    pub used_gpu: bool,
    pub diff_ms: f64,
    pub resize_ms: f64,
    pub encode_ms: f64,
    pub total_ms: f64,
}

#[derive(Debug)]
pub(crate) enum ProbeError {
    #[cfg(not(any(windows, unix)))]
    Unsupported,
    #[cfg(any(windows, unix))]
    NotFound,
    #[cfg(any(windows, unix))]
    Load,
    #[cfg(any(windows, unix))]
    MissingExport,
    #[cfg(any(windows, unix))]
    AbiMismatch,
    #[cfg(any(windows, unix))]
    BadVersion,
    #[cfg(any(windows, unix))]
    UnknownProfile,
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn probe(_path: &Path, _tier: u32) -> Result<Probed, ProbeError> {
    Err(ProbeError::Unsupported)
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn infer(_path: &Path, _frame: GpuFrameHandle, _flags: u32) -> Option<Inferred> {
    None
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn encode(
    _path: &Path,
    _frame: GpuFrameHandle,
    _request: EncodeRequest,
) -> Option<Encoded> {
    None
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn unload_all() {}

#[cfg(any(windows, unix))]
pub(crate) use dynamic::{encode, infer, probe, unload_all};

#[cfg(any(windows, unix))]
mod dynamic {
    use super::{
        AccelProfTimings, EncodeRequest, Encoded, GpuFrameHandle, Inferred, Instant, Path, PathBuf,
        ProbeError, Probed,
    };
    use std::collections::HashMap;
    use std::ffi::{c_char, c_void, CStr};
    #[cfg(unix)]
    use std::ffi::{c_int, CString};
    #[cfg(unix)]
    use std::os::unix::ffi::OsStrExt;
    #[cfg(windows)]
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::NonNull;
    use std::sync::{Arc, LazyLock, Mutex, PoisonError};

    type AbiVersionFn = unsafe extern "C" fn() -> u32;
    type PluginVersionFn = unsafe extern "C" fn() -> *const c_char;
    type SelectProfileFn = unsafe extern "C" fn(u32) -> u32;
    type InferGpuHandleFn =
        unsafe extern "C" fn(u64, u32, u32, u32, *mut FebecoProfTimingsC, *mut c_char, u32) -> i32;

    type EncodeGpuFrameFn = unsafe extern "C" fn(
        u64,
        u32,
        u32,
        u32,
        u32,
        u32,
        u32,
        *mut u8,
        u32,
        *mut u32,
        *mut FebecoEncodeStatsC,
    ) -> i32;

    /// `FebecoEncodeStatsC` of `ABI.md`.
    #[repr(C)]
    #[derive(Default)]
    struct FebecoEncodeStatsC {
        diff_ms: f64,
        resize_ms: f64,
        encode_ms: f64,
        total_ms: f64,
        out_width: u32,
        out_height: u32,
        unchanged: u32,
        used_gpu: u32,
    }

    /// `FebecoProfTimingsC` of `ABI.md`.
    #[repr(C)]
    #[derive(Default)]
    struct FebecoProfTimingsC {
        interop_ms: f64,
        infer_ms: f64,
        post_ms: f64,
        total_ms: f64,
        zero_copy: u32,
        cuda_graph: u32,
    }

    const SCENE_CAP: usize = 256;
    const MAX_VERSION_LEN: usize = 128;

    #[cfg(windows)]
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
        fn SetThreadErrorMode(mode: u32, old_mode: *mut u32) -> i32;
    }

    #[cfg(unix)]
    #[cfg_attr(any(target_os = "linux", target_os = "android"), link(name = "dl"))]
    extern "C" {
        fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    /// Owns one reference to an open library.
    struct Library(NonNull<c_void>);

    impl Library {
        /// Loads an absolute path. Dependencies are resolved from the DLL's own
        /// directory and the system defaults.
        #[cfg(windows)]
        fn open(path: &Path) -> Option<Self> {
            const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x0000_0100;
            const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;
            const SEM_FAILCRITICALERRORS: u32 = 0x0001;

            let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
            if wide.contains(&0) {
                return None;
            }
            wide.push(0);
            // SAFETY: `wide` is NUL-terminated and outlives the call. The error
            // mode (suppressing modal loader dialogs) is restored afterwards.
            let module = unsafe {
                let mut old = 0;
                let changed = SetThreadErrorMode(SEM_FAILCRITICALERRORS, &mut old);
                let module = LoadLibraryExW(
                    wide.as_ptr(),
                    std::ptr::null_mut(),
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                );
                if changed != 0 {
                    SetThreadErrorMode(old, std::ptr::null_mut());
                }
                module
            };
            NonNull::new(module).map(Self)
        }

        #[cfg(unix)]
        fn open(path: &Path) -> Option<Self> {
            // POSIX specifies the flags, but their values depend on the target.
            const RTLD_NOW: c_int = if cfg!(all(target_os = "android", target_pointer_width = "32"))
            {
                0
            } else if cfg!(target_os = "haiku") {
                1
            } else {
                2
            };
            const RTLD_LOCAL: c_int = if cfg!(target_vendor = "apple") {
                4
            } else if cfg!(any(target_os = "netbsd", target_os = "nto")) {
                0x200
            } else if cfg!(target_os = "aix") {
                0x80000
            } else {
                0
            };

            let path = CString::new(path.as_os_str().as_bytes()).ok()?;
            // SAFETY: the path is NUL-terminated and outlives the call.
            let module = unsafe { dlopen(path.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
            NonNull::new(module).map(Self)
        }

        fn symbol(&self, name: &CStr) -> Result<*mut c_void, ProbeError> {
            // SAFETY: the library is open and `name` is a NUL-terminated string.
            let address = unsafe {
                #[cfg(windows)]
                let address = GetProcAddress(self.0.as_ptr(), name.as_ptr());
                #[cfg(unix)]
                let address = dlsym(self.0.as_ptr(), name.as_ptr());
                address
            };
            // Even if dlsym successfully resolves a null address, it is not callable.
            if address.is_null() {
                Err(ProbeError::MissingExport)
            } else {
                Ok(address)
            }
        }
    }

    impl Drop for Library {
        fn drop(&mut self) {
            // SAFETY: this Library owns one successful loader reference.
            unsafe {
                #[cfg(windows)]
                FreeLibrary(self.0.as_ptr());
                #[cfg(unix)]
                dlclose(self.0.as_ptr());
            }
        }
    }

    /// Copies the plugin's version string before the module is unloaded.
    ///
    /// # Safety
    /// `ptr` must be null or point to a NUL-terminated string.
    unsafe fn read_version(ptr: *const c_char) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let mut bytes = Vec::new();
        for i in 0..=MAX_VERSION_LEN {
            // SAFETY: every earlier byte was non-NUL, so `i` is within the string.
            let byte = unsafe { *ptr.add(i) } as u8;
            if byte == 0 {
                return String::from_utf8(bytes).ok().filter(|s| !s.is_empty());
            }
            bytes.push(byte);
        }
        None
    }

    /// Profile ids returned by `febeco_accel_select_profile`.
    fn profile(id: u32) -> Option<(&'static str, &'static str)> {
        match id {
            1 => Some(("cpu-avx2", "q4")),
            2 => Some(("vulkan-q4", "q4")),
            3 => Some(("cuda-int4", "int4")),
            4 => Some(("tensorrt-fp8", "fp8")),
            5 => Some(("cuda-nvfp4", "nvfp4")),
            _ => None,
        }
    }

    /// A loaded plugin that passed the version checks.
    struct Opened {
        library: Library,
        path: PathBuf,
        abi_version: u32,
        version: String,
        select_profile: SelectProfileFn,
    }

    fn open_plugin(path: &Path) -> Result<Opened, ProbeError> {
        // An absolute path keeps the loader from searching for the file elsewhere.
        let path = std::path::absolute(path).map_err(|_| ProbeError::NotFound)?;
        if !path.is_file() {
            return Err(ProbeError::NotFound);
        }
        let library = Library::open(&path).ok_or(ProbeError::Load)?;

        // SAFETY: ABI.md fixes this export's signature, for every ABI version.
        let abi_version: AbiVersionFn = unsafe {
            std::mem::transmute::<*mut c_void, AbiVersionFn>(
                library.symbol(c"febeco_accel_abi_version")?,
            )
        };
        // SAFETY: as above. Nothing else is called until the version matches.
        let abi_version = unsafe { abi_version() };
        if abi_version != crate::ABI_VERSION && abi_version != crate::ABI_VERSION_V2 {
            return Err(ProbeError::AbiMismatch);
        }

        // SAFETY: the plugin declared a known ABI version, so the signatures match.
        let (plugin_version, select_profile) = unsafe {
            (
                std::mem::transmute::<*mut c_void, PluginVersionFn>(
                    library.symbol(c"febeco_accel_plugin_version")?,
                ),
                std::mem::transmute::<*mut c_void, SelectProfileFn>(
                    library.symbol(c"febeco_accel_select_profile")?,
                ),
            )
        };
        // SAFETY: ABI.md requires a static NUL-terminated string or null, and
        // `library` is still loaded while it is copied.
        let version = unsafe { read_version(plugin_version()) }.ok_or(ProbeError::BadVersion)?;

        Ok(Opened {
            library,
            path,
            abi_version,
            version,
            select_profile,
        })
    }

    pub(crate) fn probe(path: &Path, tier: u32) -> Result<Probed, ProbeError> {
        let opened = open_plugin(path)?;
        // SAFETY: ABI-checked function taking and returning plain integers, and
        // `opened.library` is still loaded.
        let (backend, quant) =
            profile(unsafe { (opened.select_profile)(tier) }).ok_or(ProbeError::UnknownProfile)?;

        Ok(Probed {
            path: opened.path,
            version: opened.version,
            backend,
            quant,
        })
    }

    /// An ABI v2 plugin kept loaded for repeated calls. Both exports are
    /// optional, but at least one is present.
    struct V2Plugin {
        infer: Option<InferGpuHandleFn>,
        encode: Option<EncodeGpuFrameFn>,
        /// Keeps the functions mapped.
        _library: Library,
    }

    // SAFETY: a module handle and its exports are valid process-wide, and
    // ABI.md allows the host to call from any thread.
    unsafe impl Send for V2Plugin {}

    type Cache = HashMap<PathBuf, Arc<Mutex<V2Plugin>>>;

    static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);

    fn load_v2_plugin(path: &Path) -> Option<V2Plugin> {
        let opened = open_plugin(path).ok()?;
        if opened.abi_version != crate::ABI_VERSION_V2 {
            return None;
        }
        let library = opened.library;
        // SAFETY: the plugin declared ABI v2, which fixes both signatures.
        let infer = library
            .symbol(c"febeco_accel_infer_gpu_handle")
            .ok()
            .map(|s| unsafe { std::mem::transmute::<*mut c_void, InferGpuHandleFn>(s) });
        // SAFETY: as above (ABI v2.1).
        let encode = library
            .symbol(c"febeco_accel_encode_gpu_frame")
            .ok()
            .map(|s| unsafe { std::mem::transmute::<*mut c_void, EncodeGpuFrameFn>(s) });
        (infer.is_some() || encode.is_some()).then_some(V2Plugin {
            infer,
            encode,
            _library: library,
        })
    }

    /// Returns the cached plugin, loading it on first use. Failures are not
    /// cached, so a plugin dropped in later is picked up.
    fn cached(path: &Path) -> Option<Arc<Mutex<V2Plugin>>> {
        let path = std::path::absolute(path).ok()?;
        let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = cache.get(&path) {
            return Some(Arc::clone(found));
        }
        let loaded = Arc::new(Mutex::new(load_v2_plugin(&path)?));
        cache.insert(path, Arc::clone(&loaded));
        Some(loaded)
    }

    pub(crate) fn unload_all() {
        CACHE.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    /// NaN or infinity would not survive serialisation.
    fn ms(v: f64) -> f64 {
        if v.is_finite() {
            v.max(0.0)
        } else {
            0.0
        }
    }

    pub(crate) fn encode(
        path: &Path,
        frame: GpuFrameHandle,
        request: EncodeRequest,
    ) -> Option<Encoded> {
        let plugin = cached(path)?;
        let plugin = plugin.lock().unwrap_or_else(PoisonError::into_inner);
        let encode = plugin.encode?;
        let mut buffer = vec![0u8; request.capacity as usize];
        let mut size = 0u32;
        let mut stats = FebecoEncodeStatsC::default();

        // SAFETY: the out pointers are valid for the capacity passed and outlive
        // the call, and the plugin stays loaded while `plugin` is held.
        let status = unsafe {
            encode(
                frame.shared_handle,
                frame.width,
                frame.height,
                request.max_width,
                request.format,
                request.quality,
                u32::from(request.skip_if_unchanged),
                buffer.as_mut_ptr(),
                request.capacity,
                &mut size,
                &mut stats,
            )
        };
        let unchanged = stats.unchanged != 0;
        let size = size as usize;
        // A frame may only be skipped when asked for, and then has no bytes;
        // any other frame has some, within the buffer.
        let consistent = if unchanged {
            request.skip_if_unchanged && size == 0
        } else {
            size > 0 && size <= buffer.len()
        };
        if status != 0 || !consistent || stats.out_width == 0 || stats.out_height == 0 {
            return None;
        }

        Some(Encoded {
            // Copied so that the result does not keep the worst-case allocation.
            bytes: buffer[..size].to_vec(),
            width: stats.out_width,
            height: stats.out_height,
            unchanged,
            used_gpu: stats.used_gpu != 0,
            diff_ms: ms(stats.diff_ms),
            resize_ms: ms(stats.resize_ms),
            encode_ms: ms(stats.encode_ms),
            total_ms: ms(stats.total_ms),
        })
    }

    pub(crate) fn infer(path: &Path, frame: GpuFrameHandle, flags: u32) -> Option<Inferred> {
        let plugin = cached(path)?;
        let plugin = plugin.lock().unwrap_or_else(PoisonError::into_inner);
        let infer = plugin.infer?;
        let mut timings = FebecoProfTimingsC::default();
        let mut scene = [0u8; SCENE_CAP];

        let start = Instant::now();
        // SAFETY: both out pointers are valid for the sizes passed and outlive
        // the call, and the plugin stays loaded while `plugin` is held.
        let status = unsafe {
            infer(
                frame.shared_handle,
                frame.width,
                frame.height,
                flags,
                &mut timings,
                scene.as_mut_ptr().cast(),
                SCENE_CAP as u32,
            )
        };
        let end = Instant::now();
        if status != 0 {
            return None;
        }

        // Unterminated, empty or non-UTF-8 output counts as a failed inference.
        let len = scene.iter().position(|&b| b == 0).filter(|&len| len > 0)?;
        let scene = std::str::from_utf8(&scene[..len]).ok()?.to_owned();
        Some(Inferred {
            scene,
            timings: AccelProfTimings {
                interop_ms: ms(timings.interop_ms),
                infer_ms: ms(timings.infer_ms),
                post_ms: ms(timings.post_ms),
                ax_overlap_ms: 0.0,
                total_ms: ms(timings.total_ms),
                zero_copy: timings.zero_copy != 0,
                cuda_graph: timings.cuda_graph != 0,
            },
            span: (start, end),
        })
    }
}
