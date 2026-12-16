//! Minimal Win32 FFI: present display adapters and NVIDIA runtime DLLs.

use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::null_mut;

use crate::Adapter;

const DISPLAY_CLASS: &str = "{4d36e968-e325-11ce-bfc1-08002be10318}";
const CLASS_ROOT: &str = r"SYSTEM\CurrentControlSet\Control\Class";

const HKEY_LOCAL_MACHINE: isize = 0x8000_0002_u32 as i32 as isize;
const RRF_RT_ANY: u32 = 0x0000_ffff;
const CM_GETIDLIST_FILTER_PRESENT: u32 = 0x100;
const CM_GETIDLIST_FILTER_CLASS: u32 = 0x200;
const CM_DRP_DRIVER: u32 = 0x0a;
const CR_SUCCESS: u32 = 0;
const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x0000_0008;
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(
        key: isize,
        sub_key: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
}

#[link(name = "cfgmgr32")]
extern "system" {
    fn CM_Get_Device_ID_List_SizeW(len: *mut u32, filter: *const u16, flags: u32) -> u32;
    fn CM_Get_Device_ID_ListW(filter: *const u16, buffer: *mut u16, len: u32, flags: u32) -> u32;
    fn CM_Locate_DevNodeW(dev_inst: *mut u32, device_id: *const u16, flags: u32) -> u32;
    fn CM_Get_DevNode_Registry_PropertyW(
        dev_inst: u32,
        property: u32,
        kind: *mut u32,
        buffer: *mut c_void,
        len: *mut u32,
        flags: u32,
    ) -> u32;
}

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(file_name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

fn from_wide(units: &[u16]) -> String {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// Reads a raw `HKLM` value of at most 512 bytes.
fn reg_value(sub_key: &[u16], name: &str) -> Option<Vec<u8>> {
    let name = wide(name);
    let mut data = vec![0_u8; 512];
    let mut size = data.len() as u32;
    // SAFETY: both strings are NUL-terminated and `size` is the length of `data`.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            sub_key.as_ptr(),
            name.as_ptr(),
            RRF_RT_ANY,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    (status == 0).then(|| {
        data.truncate(size as usize);
        data
    })
}

/// Little-endian integer from a `REG_DWORD`, `REG_QWORD` or `REG_BINARY` value.
fn le_integer(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .take(8)
        .rev()
        .fold(0, |acc, &b| (acc << 8) | u64::from(b))
}

fn read_adapter(driver_key: &str) -> Option<Adapter> {
    let path = wide(format!(r"{CLASS_ROOT}\{driver_key}"));
    let desc: Vec<u16> = reg_value(&path, "DriverDesc")?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    // The 32-bit MemorySize saturates at 4 GiB, so prefer the 64-bit value.
    let bytes = reg_value(&path, "HardwareInformation.qwMemorySize")
        .or_else(|| reg_value(&path, "HardwareInformation.MemorySize"))
        .map_or(0, |v| le_integer(&v));
    Some(Adapter {
        name: from_wide(&desc),
        vram_mb: bytes / (1024 * 1024),
    })
}

/// Driver keys (`{class}\NNNN`) of the display devices that are plugged in now.
/// The registry alone also lists cards that have since been removed.
fn present_driver_keys() -> Option<Vec<String>> {
    let filter = wide(DISPLAY_CLASS);
    let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;
    let mut len = 0;
    // SAFETY: `filter` is NUL-terminated and `len` is a valid out pointer.
    if unsafe { CM_Get_Device_ID_List_SizeW(&mut len, filter.as_ptr(), flags) } != CR_SUCCESS {
        return None;
    }
    let mut ids = vec![0_u16; len as usize];
    // SAFETY: `ids` holds exactly `len` UTF-16 units.
    if unsafe { CM_Get_Device_ID_ListW(filter.as_ptr(), ids.as_mut_ptr(), len, flags) }
        != CR_SUCCESS
    {
        return None;
    }

    let keys = ids
        .split(|&u| u == 0)
        .filter(|id| !id.is_empty())
        .filter_map(|id| {
            let id: Vec<u16> = id.iter().copied().chain(Some(0)).collect();
            let mut dev_inst = 0;
            // SAFETY: `id` is NUL-terminated and `dev_inst` is a valid out pointer.
            if unsafe { CM_Locate_DevNodeW(&mut dev_inst, id.as_ptr(), 0) } != CR_SUCCESS {
                return None;
            }
            let mut key = [0_u16; 128];
            let mut size = std::mem::size_of_val(&key) as u32;
            // SAFETY: `size` is the byte length of `key`.
            let status = unsafe {
                CM_Get_DevNode_Registry_PropertyW(
                    dev_inst,
                    CM_DRP_DRIVER,
                    null_mut(),
                    key.as_mut_ptr().cast(),
                    &mut size,
                    0,
                )
            };
            (status == CR_SUCCESS).then(|| from_wide(&key))
        })
        .collect();
    Some(keys)
}

pub(crate) fn adapters() -> Vec<Adapter> {
    let keys = present_driver_keys().unwrap_or_else(|| {
        (0..10)
            .map(|i| format!(r"{DISPLAY_CLASS}\{i:04}"))
            .collect()
    });
    keys.iter().filter_map(|k| read_adapter(k)).collect()
}

fn loads(file: &OsStr, flags: u32) -> bool {
    let file = wide(file);
    // SAFETY: `file` is NUL-terminated; the handle is released immediately.
    unsafe {
        let module = LoadLibraryExW(file.as_ptr(), null_mut(), flags);
        if module.is_null() {
            return false;
        }
        FreeLibrary(module);
    }
    true
}

pub(crate) fn has_cuda() -> bool {
    // Installed by the display driver; never load it from anywhere else.
    loads(OsStr::new("nvcuda.dll"), LOAD_LIBRARY_SEARCH_SYSTEM32)
}

pub(crate) fn has_tensorrt() -> bool {
    // TensorRT is usually on PATH. Resolve the full path ourselves so that the
    // current directory and relative PATH entries are never searched.
    let system32 = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32"));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = system32
        .into_iter()
        .chain(std::env::split_paths(&path).filter(|d| d.is_absolute()))
        .collect();
    ["nvinfer_10.dll", "nvinfer.dll"].iter().any(|dll| {
        dirs.iter()
            .map(|d| d.join(dll))
            .filter(|f| f.is_file())
            .any(|f| loads(f.as_os_str(), LOAD_WITH_ALTERED_SEARCH_PATH))
    })
}
