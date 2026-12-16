//! Linux probe: GPUs from procfs/sysfs and NVIDIA runtime libraries on disk.
//!
//! Only plain file reads and metadata checks: no subprocesses, no `dlopen`.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use crate::Adapter;

const NVIDIA_PROC_GPUS: &str = "/proc/driver/nvidia/gpus";
const DRM_CLASS: &str = "/sys/class/drm";
const PCI_DEVICES: &str = "/sys/bus/pci/devices";

const VENDOR_NVIDIA: u16 = 0x10de;
const VENDOR_AMD: u16 = 0x1002;
const VENDOR_INTEL: u16 = 0x8086;

/// Directories searched for shared libraries after `LD_LIBRARY_PATH`.
const LIBRARY_DIRS: [&str; 8] = [
    "/lib/x86_64-linux-gnu",
    "/usr/lib/x86_64-linux-gnu",
    "/usr/lib64",
    "/usr/local/cuda/lib64",
    "/lib/aarch64-linux-gnu",
    "/usr/lib/aarch64-linux-gnu",
    "/usr/lib/wsl/lib",
    "/usr/lib",
];

const CUDA_LIBS: [&str; 2] = ["libcuda.so.1", "libcuda.so"];
const TENSORRT_LIBS: [&str; 3] = ["libnvinfer.so.10", "libnvinfer.so.8", "libnvinfer.so"];

/// Marketing name and VRAM (MiB) of common NVIDIA PCI device IDs, used when
/// the driver exposes no memory size (the proprietary driver never does).
const NVIDIA_DEVICES: &[(u16, &str, u64)] = &[
    // Turing
    (0x1e04, "NVIDIA GeForce RTX 2080 Ti", 11264),
    (0x1e07, "NVIDIA GeForce RTX 2080 Ti", 11264),
    (0x1e82, "NVIDIA GeForce RTX 2080", 8192),
    (0x1e87, "NVIDIA GeForce RTX 2080", 8192),
    (0x1e81, "NVIDIA GeForce RTX 2080 SUPER", 8192),
    (0x1f02, "NVIDIA GeForce RTX 2070", 8192),
    (0x1f07, "NVIDIA GeForce RTX 2070", 8192),
    (0x1e84, "NVIDIA GeForce RTX 2070 SUPER", 8192),
    (0x1f08, "NVIDIA GeForce RTX 2060", 6144),
    (0x1f06, "NVIDIA GeForce RTX 2060 SUPER", 8192),
    (0x1eb8, "NVIDIA Tesla T4", 16384),
    // Ampere
    (0x2203, "NVIDIA GeForce RTX 3090 Ti", 24576),
    (0x2204, "NVIDIA GeForce RTX 3090", 24576),
    (0x2208, "NVIDIA GeForce RTX 3080 Ti", 12288),
    (0x2206, "NVIDIA GeForce RTX 3080", 10240),
    (0x2216, "NVIDIA GeForce RTX 3080", 10240),
    (0x220a, "NVIDIA GeForce RTX 3080", 12288),
    (0x2482, "NVIDIA GeForce RTX 3070 Ti", 8192),
    (0x2484, "NVIDIA GeForce RTX 3070", 8192),
    (0x2488, "NVIDIA GeForce RTX 3070", 8192),
    (0x2486, "NVIDIA GeForce RTX 3060 Ti", 8192),
    (0x2489, "NVIDIA GeForce RTX 3060 Ti", 8192),
    (0x2503, "NVIDIA GeForce RTX 3060", 12288),
    (0x2504, "NVIDIA GeForce RTX 3060", 12288),
    (0x2487, "NVIDIA GeForce RTX 3060", 12288),
    (0x2230, "NVIDIA RTX A6000", 49152),
    (0x2231, "NVIDIA RTX A5000", 24576),
    (0x20b0, "NVIDIA A100-SXM4-40GB", 40960),
    (0x20b2, "NVIDIA A100-SXM4-80GB", 81920),
    (0x20b5, "NVIDIA A100 80GB PCIe", 81920),
    // Ada Lovelace
    (0x2684, "NVIDIA GeForce RTX 4090", 24576),
    (0x2685, "NVIDIA GeForce RTX 4090 D", 24576),
    (0x2702, "NVIDIA GeForce RTX 4080 SUPER", 16384),
    (0x2704, "NVIDIA GeForce RTX 4080", 16384),
    (0x2705, "NVIDIA GeForce RTX 4070 Ti SUPER", 16384),
    (0x2782, "NVIDIA GeForce RTX 4070 Ti", 12288),
    (0x2783, "NVIDIA GeForce RTX 4070 SUPER", 12288),
    (0x2786, "NVIDIA GeForce RTX 4070", 12288),
    (0x2803, "NVIDIA GeForce RTX 4060 Ti", 8192),
    (0x2805, "NVIDIA GeForce RTX 4060 Ti", 16384),
    (0x2882, "NVIDIA GeForce RTX 4060", 8192),
    (0x26b1, "NVIDIA RTX 6000 Ada Generation", 49152),
    (0x26b5, "NVIDIA L40", 49152),
    (0x26b9, "NVIDIA L40S", 49152),
    (0x27b8, "NVIDIA L4", 24576),
    (0x2330, "NVIDIA H100 80GB HBM3", 81920),
    (0x2331, "NVIDIA H100 PCIe", 81920),
    // Blackwell
    (0x2b85, "NVIDIA GeForce RTX 5090", 32768),
    (0x2c02, "NVIDIA GeForce RTX 5080", 16384),
    (0x2c05, "NVIDIA GeForce RTX 5070 Ti", 16384),
    (0x2f04, "NVIDIA GeForce RTX 5070", 12288),
];

fn read_trimmed(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The `Model:` value of `/proc/driver/nvidia/gpus/*/information`.
pub(crate) fn parse_nvidia_model(information: &str) -> Option<String> {
    information.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        let value = value.trim();
        (key.trim() == "Model" && !value.is_empty()).then(|| value.to_owned())
    })
}

/// A sysfs PCI ID such as `0x10de`.
pub(crate) fn parse_pci_id(text: &str) -> Option<u16> {
    let text = text.trim();
    let hex = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    u16::from_str_radix(hex, 16).ok()
}

/// `mem_info_vram_total` (bytes) in MiB; zero means unknown.
pub(crate) fn parse_vram_mb(text: &str) -> Option<u64> {
    let mb = text.trim().parse::<u64>().ok()? / (1024 * 1024);
    (mb > 0).then_some(mb)
}

pub(crate) fn nvidia_device(device: u16) -> Option<(&'static str, u64)> {
    NVIDIA_DEVICES
        .iter()
        .find(|(id, ..)| *id == device)
        .map(|&(_, name, vram)| (name, vram))
}

/// Best name for a DRM adapter that has no NVIDIA procfs entry.
fn drm_name(vendor: u16, device: u16, vram_mb: u64, product: Option<String>) -> Option<String> {
    if let Some(product) = product {
        return Some(product);
    }
    let name = match vendor {
        VENDOR_NVIDIA => nvidia_device(device).map_or("NVIDIA GPU", |(name, _)| name),
        // APUs only reserve a small carve-out; "Graphics" marks them integrated.
        VENDOR_AMD if vram_mb >= 4096 => "AMD Radeon GPU",
        VENDOR_AMD => "AMD Radeon Graphics",
        VENDOR_INTEL => "Intel Graphics",
        _ => return None,
    };
    Some(name.to_owned())
}

/// PCI address (`0000:65:00.0`) a sysfs `device` link points at.
fn pci_address(device_link: &Path) -> Option<String> {
    let target = fs::read_link(device_link).ok()?;
    Some(target.file_name()?.to_string_lossy().into_owned())
}

/// NVIDIA GPUs under `proc_gpus`, as `(pci address, adapter)`.
pub(crate) fn nvidia_proc_adapters(proc_gpus: &Path, pci_devices: &Path) -> Vec<(String, Adapter)> {
    let Ok(entries) = fs::read_dir(proc_gpus) else {
        return Vec::new();
    };
    let mut found: Vec<(String, Adapter)> = entries
        .flatten()
        .filter_map(|entry| {
            let info = fs::read_to_string(entry.path().join("information")).ok()?;
            let name = parse_nvidia_model(&info)?;
            let address = entry.file_name().to_string_lossy().into_owned();
            let vram_mb = read_trimmed(&pci_devices.join(&address).join("device"))
                .and_then(|d| parse_pci_id(&d))
                .and_then(nvidia_device)
                .map_or(0, |(_, vram)| vram);
            Some((address, Adapter { name, vram_mb }))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// `cardN` entries of `drm_class` (connectors such as `card1-DP-1` are skipped)
/// whose PCI address is not in `skip`.
pub(crate) fn drm_adapters(drm_class: &Path, skip: &[String]) -> Vec<Adapter> {
    let Ok(entries) = fs::read_dir(drm_class) else {
        return Vec::new();
    };
    let mut cards: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .and_then(|n| n.strip_prefix("card"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|e| e.path().join("device"))
        .collect();
    cards.sort();
    cards
        .iter()
        .filter(|device| pci_address(device).is_none_or(|a| !skip.contains(&a)))
        .filter_map(|device| {
            let vendor = parse_pci_id(&read_trimmed(&device.join("vendor"))?)?;
            let id = read_trimmed(&device.join("device"))
                .and_then(|d| parse_pci_id(&d))
                .unwrap_or(0);
            let vram_mb = read_trimmed(&device.join("mem_info_vram_total"))
                .and_then(|v| parse_vram_mb(&v))
                .or_else(|| match vendor {
                    VENDOR_NVIDIA => nvidia_device(id).map(|(_, vram)| vram),
                    _ => None,
                })
                .unwrap_or(0);
            let product = read_trimmed(&device.join("product_name"));
            let name = drm_name(vendor, id, vram_mb, product)?;
            Some(Adapter { name, vram_mb })
        })
        .collect()
}

pub(crate) fn adapters() -> Vec<Adapter> {
    let nvidia = nvidia_proc_adapters(Path::new(NVIDIA_PROC_GPUS), Path::new(PCI_DEVICES));
    let addresses: Vec<String> = nvidia.iter().map(|(a, _)| a.clone()).collect();
    let mut adapters: Vec<Adapter> = nvidia.into_iter().map(|(_, a)| a).collect();
    adapters.extend(drm_adapters(Path::new(DRM_CLASS), &addresses));
    adapters
}

/// Absolute `LD_LIBRARY_PATH` entries followed by the standard directories.
fn library_dirs(ld_library_path: Option<OsString>) -> Vec<PathBuf> {
    let env = ld_library_path.unwrap_or_default();
    std::env::split_paths(&env)
        .filter(|d| d.is_absolute())
        .chain(LIBRARY_DIRS.iter().map(PathBuf::from))
        .collect()
}

/// Whether any of `names` exists as a file (symlinks followed) in `dirs`.
pub(crate) fn find_library(dirs: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    dirs.iter()
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|path| fs::metadata(path).is_ok_and(|m| m.is_file()))
}

pub(crate) fn has_cuda() -> bool {
    find_library(
        &library_dirs(std::env::var_os("LD_LIBRARY_PATH")),
        &CUDA_LIBS,
    )
    .is_some()
}

pub(crate) fn has_tensorrt() -> bool {
    find_library(
        &library_dirs(std::env::var_os("LD_LIBRARY_PATH")),
        &TENSORRT_LIBS,
    )
    .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fresh empty directory under the system temp dir, removed on drop.
    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "febeco-hw-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, rel: &str, text: &str) -> PathBuf {
            let path = self.0.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const RTX_3080_INFO: &str = "Model: \t\t NVIDIA GeForce RTX 3080\nIRQ:   \t\t 91\n\
        GPU UUID: \t GPU-c1d67779\nBus Location: \t 0000:65:00.0\nGPU Excluded:\t No\n";

    #[test]
    fn parses_nvidia_model() {
        assert_eq!(
            parse_nvidia_model(RTX_3080_INFO).as_deref(),
            Some("NVIDIA GeForce RTX 3080")
        );
        assert_eq!(parse_nvidia_model("IRQ: 91\nModel:   \n"), None);
        assert_eq!(parse_nvidia_model(""), None);
        // Only the exact key counts.
        assert_eq!(parse_nvidia_model("Model Number: X\n"), None);
    }

    #[test]
    fn parses_drm_values() {
        assert_eq!(parse_pci_id("0x10de\n"), Some(VENDOR_NVIDIA));
        assert_eq!(parse_pci_id("1002"), Some(VENDOR_AMD));
        assert_eq!(parse_pci_id("0x8086"), Some(VENDOR_INTEL));
        assert_eq!(parse_pci_id("zz"), None);
        assert_eq!(parse_vram_mb("17163091968\n"), Some(16368));
        assert_eq!(parse_vram_mb("0"), None);
        assert_eq!(parse_vram_mb("n/a"), None);
    }

    #[test]
    fn nvidia_vram_fallback() {
        for (id, vram) in [
            (0x2206, 10240),
            (0x2216, 10240),
            (0x2204, 24576),
            (0x2684, 24576),
            (0x2704, 16384),
            (0x2b85, 32768),
        ] {
            assert_eq!(nvidia_device(id).map(|d| d.1), Some(vram), "{id:#06x}");
        }
        assert_eq!(nvidia_device(0xffff), None);
        // Every ID appears once.
        for (i, (id, ..)) in NVIDIA_DEVICES.iter().enumerate() {
            assert!(
                NVIDIA_DEVICES[i + 1..]
                    .iter()
                    .all(|(other, ..)| other != id),
                "duplicate {id:#06x}"
            );
        }
    }

    #[test]
    fn reads_nvidia_proc_and_drm_fixtures() {
        let fx = Fixture::new();
        let proc_gpus = fx.0.join("proc");
        let pci = fx.0.join("pci");
        let drm = fx.0.join("drm");
        fx.write("proc/0000:65:00.0/information", RTX_3080_INFO);
        fx.write("pci/0000:65:00.0/device", "0x2216\n");

        let nvidia = nvidia_proc_adapters(&proc_gpus, &pci);
        assert_eq!(nvidia.len(), 1);
        assert_eq!(nvidia[0].0, "0000:65:00.0");
        assert_eq!(nvidia[0].1.name, "NVIDIA GeForce RTX 3080");
        assert_eq!(nvidia[0].1.vram_mb, 10240);

        // card1 is the same NVIDIA GPU, card2 an AMD dGPU, card3 an Intel iGPU,
        // card4 an unknown vendor; card1-DP-1 is a connector.
        for (addr, vendor, device) in [
            ("0000:65:00.0", "0x10de", "0x2216"),
            ("0000:03:00.0", "0x1002", "0x744c"),
            ("0000:00:02.0", "0x8086", "0xa780"),
            ("0000:00:05.0", "0x1af4", "0x1050"),
        ] {
            fx.write(&format!("pci/{addr}/vendor"), vendor);
            fx.write(&format!("pci/{addr}/device"), device);
        }
        fx.write("pci/0000:03:00.0/mem_info_vram_total", "25753026560\n");
        fs::create_dir_all(&drm).unwrap();
        for (card, addr) in [
            ("card1", "0000:65:00.0"),
            ("card2", "0000:03:00.0"),
            ("card3", "0000:00:02.0"),
            ("card4", "0000:00:05.0"),
        ] {
            fs::create_dir_all(drm.join(card)).unwrap();
            std::os::unix::fs::symlink(pci.join(addr), drm.join(card).join("device")).unwrap();
        }
        fx.write("drm/card1-DP-1/device/vendor", "0x10de");

        let all = drm_adapters(&drm, &[]);
        let summary: Vec<(&str, u64)> = all.iter().map(|a| (a.name.as_str(), a.vram_mb)).collect();
        assert_eq!(
            summary,
            [
                ("NVIDIA GeForce RTX 3080", 10240),
                ("AMD Radeon GPU", 24560),
                ("Intel Graphics", 0),
            ]
        );

        // The NVIDIA card already found in procfs is not listed twice.
        let rest = drm_adapters(&drm, &["0000:65:00.0".to_owned()]);
        assert_eq!(rest.len(), 2);
        assert_eq!(rest[0].name, "AMD Radeon GPU");

        // Missing directories yield nothing.
        assert!(nvidia_proc_adapters(&fx.0.join("none"), &pci).is_empty());
        assert!(drm_adapters(&fx.0.join("none"), &[]).is_empty());
    }

    #[test]
    fn finds_libraries() {
        let fx = Fixture::new();
        let real = fx.write("a/libcuda.so.580.0", "");
        std::os::unix::fs::symlink(&real, fx.0.join("a/libcuda.so.1")).unwrap();
        std::os::unix::fs::symlink(fx.0.join("missing"), fx.0.join("a/libnvinfer.so")).unwrap();
        fx.write("b/libnvinfer.so.10", "");
        fs::create_dir_all(fx.0.join("c/libnvinfer.so.8")).unwrap();

        let a = vec![fx.0.join("a")];
        assert_eq!(
            find_library(&a, &CUDA_LIBS),
            Some(fx.0.join("a/libcuda.so.1"))
        );
        // A dangling symlink does not count.
        assert_eq!(find_library(&a, &TENSORRT_LIBS), None);
        let ab = vec![fx.0.join("a"), fx.0.join("b")];
        assert_eq!(
            find_library(&ab, &TENSORRT_LIBS),
            Some(fx.0.join("b/libnvinfer.so.10"))
        );
        // Directories named like a library do not count.
        assert_eq!(find_library(&[fx.0.join("c")], &TENSORRT_LIBS), None);
    }

    #[test]
    fn library_dirs_put_ld_library_path_first() {
        let dirs = library_dirs(Some(OsString::from("/opt/trt/lib:relative/lib::/opt/cuda")));
        assert_eq!(dirs[0], Path::new("/opt/trt/lib"));
        assert_eq!(dirs[1], Path::new("/opt/cuda"));
        assert_eq!(dirs.len(), 2 + LIBRARY_DIRS.len());
        assert_eq!(library_dirs(None).len(), LIBRARY_DIRS.len());
    }
}
