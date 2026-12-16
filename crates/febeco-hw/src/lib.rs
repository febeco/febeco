//! Lightweight dependency-free hardware & GPU tier detector.
//!
//! [`probe_hardware`] never spawns processes. On Windows it reads display
//! adapters from the registry and checks the NVIDIA runtime DLLs; on Linux it
//! reads `/proc/driver/nvidia` and `/sys/class/drm` and looks for the CUDA and
//! TensorRT shared libraries on disk; elsewhere it reports [`GpuTier::CpuOnly`].

use std::time::Instant;

pub use febeco_contracts::{FebecoError, FebecoResult, GpuTier, HardwareProfile};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod win;

/// Adapters that render in software or only forward a display.
const VIRTUAL_ADAPTERS: [&str; 10] = [
    "microsoft basic",
    "microsoft remote display",
    "microsoft hyper-v",
    "virtual",
    "vmware",
    "remote display",
    "indirect display",
    "displaylink",
    "parsec",
    "citrix",
];

struct Adapter {
    name: String,
    vram_mb: u64,
}

/// Lowercase alphanumeric words of an adapter name, without `(R)` / `(TM)`.
fn tokens(name: &str) -> Vec<String> {
    name.to_lowercase()
        .replace("(r)", " ")
        .replace("(tm)", " ")
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect()
}

fn has_token(tokens: &[String], wanted: &[&str]) -> bool {
    tokens.iter().any(|t| wanted.contains(&t.as_str()))
}

/// Four-digit model number following `RTX` (`RTX 4090`, `RTX4090D`).
fn rtx_model(tokens: &[String]) -> Option<u32> {
    tokens.iter().enumerate().find_map(|(i, token)| {
        let rest = token.strip_prefix("rtx")?;
        let rest = if rest.is_empty() {
            tokens.get(i + 1)?
        } else {
            rest
        };
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        (digits.len() == 4).then(|| digits.parse().ok())?
    })
}

const BLACKWELL_DATACENTER: [&str; 5] = ["b100", "b200", "b300", "gb200", "gb300"];
const ADA_DATACENTER: [&str; 5] = ["l4", "l40", "l40s", "h100", "h200"];

fn is_nvidia(lower: &str, tokens: &[String]) -> bool {
    if ["amd", "radeon", "intel", "apple"]
        .iter()
        .any(|v| lower.contains(v))
    {
        return false;
    }
    ["nvidia", "geforce", "quadro", "tesla"]
        .iter()
        .any(|v| lower.contains(v))
        || tokens
            .iter()
            .any(|t| t.starts_with("rtx") || t.starts_with("gtx"))
        || has_token(tokens, &BLACKWELL_DATACENTER)
        || has_token(tokens, &ADA_DATACENTER)
}

fn tier_for(name: &str, has_cuda: bool) -> GpuTier {
    let lower = name.trim().to_lowercase();
    if lower.is_empty() {
        return GpuTier::CpuOnly;
    }
    let tokens = tokens(&lower);
    if !is_nvidia(&lower, &tokens) {
        return if VIRTUAL_ADAPTERS.iter().any(|v| lower.contains(v)) {
            GpuTier::CpuOnly
        } else {
            GpuTier::GenericGpuVulkan
        };
    }

    // Workstation cards carry the architecture in the name. The consumer ranges
    // start at x050, so Turing's "Quadro RTX 4000/5000" does not match them.
    let model = rtx_model(&tokens);
    if has_token(&tokens, &BLACKWELL_DATACENTER)
        || has_token(&tokens, &["blackwell"])
        || matches!(model, Some(5050..=5099))
    {
        GpuTier::NvidiaBlackwellFp4
    } else if has_token(&tokens, &ADA_DATACENTER)
        || has_token(&tokens, &["ada"])
        || matches!(model, Some(4050..=4099))
    {
        GpuTier::NvidiaAdaFp8
    } else if has_cuda {
        GpuTier::NvidiaCudaInt4
    } else {
        GpuTier::GenericGpuVulkan
    }
}

/// Classifies a single adapter. An empty name means "no GPU".
///
/// RTX 40xx/50xx class hardware is classified by name alone; older NVIDIA cards
/// need CUDA and otherwise fall back to Vulkan. `probe_ms` is left at zero.
pub fn classify_gpu(
    name: &str,
    vram_mb: u64,
    has_cuda: bool,
    has_tensorrt: bool,
) -> HardwareProfile {
    let tier = tier_for(name, has_cuda);
    let quant = match tier {
        GpuTier::NvidiaBlackwellFp4 => "NVFP4",
        GpuTier::NvidiaAdaFp8 => "FP8",
        GpuTier::NvidiaCudaInt4 => "INT4 Q4_K_M",
        GpuTier::GenericGpuVulkan => "Vulkan Q4_K_M",
        GpuTier::CpuOnly => "CPU AVX2 Q4_K_M",
    };
    HardwareProfile {
        gpu_name: name.trim().to_owned(),
        vram_mb,
        tier,
        has_cuda_dll: has_cuda,
        has_tensorrt_dll: has_tensorrt,
        recommended_quant: quant.to_owned(),
        hw_video_decode: tier != GpuTier::CpuOnly,
        probe_ms: 0,
    }
}

fn is_integrated(name: &str) -> bool {
    let tokens = tokens(name);
    if has_token(&tokens, &["intel"]) {
        // Discrete Arc cards have a letter-prefixed model (A770, A370M, B580).
        let discrete = tokens.iter().any(|t| {
            let digits = t
                .strip_prefix(['a', 'b'])
                .map(|r| r.strip_suffix('m').unwrap_or(r));
            digits.is_some_and(|d| d.len() >= 2 && d.bytes().all(|b| b.is_ascii_digit()))
        });
        return !discrete;
    }
    if has_token(&tokens, &["amd", "radeon"]) {
        // APUs are "... Graphics" or three-digit mobile models such as 780M.
        let apu_model = tokens.iter().any(|t| {
            t.strip_suffix('m')
                .is_some_and(|d| d.len() == 3 && d.bytes().all(|b| b.is_ascii_digit()))
        });
        return apu_model || tokens.last().is_some_and(|t| t == "graphics");
    }
    false
}

fn tier_rank(tier: GpuTier) -> u8 {
    match tier {
        GpuTier::NvidiaBlackwellFp4 => 4,
        GpuTier::NvidiaAdaFp8 => 3,
        GpuTier::NvidiaCudaInt4 => 2,
        GpuTier::GenericGpuVulkan => 1,
        GpuTier::CpuOnly => 0,
    }
}

/// Profile of the strongest adapter: best tier, then discrete, then most VRAM.
fn select_strongest(adapters: &[Adapter], has_cuda: bool, has_tensorrt: bool) -> HardwareProfile {
    adapters
        .iter()
        .map(|a| classify_gpu(&a.name, a.vram_mb, has_cuda, has_tensorrt))
        .filter(|p| p.tier != GpuTier::CpuOnly)
        .max_by_key(|p| (tier_rank(p.tier), !is_integrated(&p.gpu_name), p.vram_mb))
        .unwrap_or_else(|| classify_gpu("", 0, has_cuda, has_tensorrt))
}

/// Detects the local hardware and returns the profile of its strongest GPU.
pub fn probe_hardware() -> HardwareProfile {
    let start = Instant::now();

    #[cfg(windows)]
    let (adapters, has_cuda, has_tensorrt) =
        (win::adapters(), win::has_cuda(), win::has_tensorrt());
    #[cfg(target_os = "linux")]
    let (adapters, has_cuda, has_tensorrt) =
        (linux::adapters(), linux::has_cuda(), linux::has_tensorrt());
    #[cfg(not(any(windows, target_os = "linux")))]
    let (adapters, has_cuda, has_tensorrt) = (Vec::<Adapter>::new(), false, false);

    let mut profile = select_strongest(&adapters, has_cuda, has_tensorrt);
    profile.probe_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    profile
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_tier(names: &[&str], has_cuda: bool, tier: GpuTier, quant: &str) {
        for name in names {
            let p = classify_gpu(name, 8192, has_cuda, false);
            assert_eq!(p.tier, tier, "{name}");
            assert_eq!(p.recommended_quant, quant, "{name}");
            assert_eq!(p.hw_video_decode, tier != GpuTier::CpuOnly, "{name}");
        }
    }

    #[test]
    fn blackwell_fp4() {
        assert_tier(
            &[
                "NVIDIA GeForce RTX 5090",
                "NVIDIA GeForce RTX 5070 Ti",
                "NVIDIA GeForce RTX 5060 Laptop GPU",
                "NVIDIA RTX PRO 6000 Blackwell Workstation Edition",
                "NVIDIA B100",
                "NVIDIA B200",
                "RTX5080",
            ],
            true,
            GpuTier::NvidiaBlackwellFp4,
            "NVFP4",
        );
    }

    #[test]
    fn ada_fp8() {
        assert_tier(
            &[
                "NVIDIA GeForce RTX 4090",
                "NVIDIA GeForce RTX 4090D",
                "NVIDIA GeForce RTX 4050 Laptop GPU",
                "NVIDIA RTX 5000 Ada Generation",
                "NVIDIA RTX 4000 SFF Ada Generation",
                "NVIDIA L40",
                "NVIDIA L40S",
                "NVIDIA H100 80GB HBM3",
            ],
            true,
            GpuTier::NvidiaAdaFp8,
            "FP8",
        );
    }

    #[test]
    fn cuda_int4() {
        assert_tier(
            &[
                "NVIDIA GeForce RTX 3090",
                "NVIDIA GeForce RTX 2060",
                "NVIDIA GeForce GTX 1080 Ti",
                "Quadro RTX 4000",
                "Quadro RTX 5000",
                "NVIDIA RTX A5000",
                "NVIDIA A100-SXM4-40GB",
                "Tesla T4",
            ],
            true,
            GpuTier::NvidiaCudaInt4,
            "INT4 Q4_K_M",
        );
    }

    #[test]
    fn generic_vulkan() {
        assert_tier(
            &[
                "AMD Radeon RX 7900 XTX",
                "AMD Radeon(TM) Graphics",
                "Intel(R) Arc(TM) B580 Graphics",
                "Intel(R) UHD Graphics 770",
                "Apple M3 Max",
            ],
            false,
            GpuTier::GenericGpuVulkan,
            "Vulkan Q4_K_M",
        );
        // An older NVIDIA card without a CUDA driver can still use Vulkan.
        assert_tier(
            &["NVIDIA GeForce GTX 1060"],
            false,
            GpuTier::GenericGpuVulkan,
            "Vulkan Q4_K_M",
        );
    }

    #[test]
    fn cpu_only() {
        assert_tier(
            &[
                "",
                "   ",
                "Microsoft Basic Display Adapter",
                "Microsoft Remote Display Adapter",
                "Parsec Virtual Display Adapter",
                "VMware SVGA 3D",
            ],
            true,
            GpuTier::CpuOnly,
            "CPU AVX2 Q4_K_M",
        );
    }

    #[test]
    fn keeps_inputs() {
        let p = classify_gpu(" NVIDIA GeForce RTX 4080 ", 16384, true, true);
        assert_eq!(p.gpu_name, "NVIDIA GeForce RTX 4080");
        assert_eq!(p.vram_mb, 16384);
        assert!(p.has_cuda_dll && p.has_tensorrt_dll);
    }

    #[test]
    fn integrated_detection() {
        for name in [
            "Intel(R) UHD Graphics 770",
            "Intel(R) Iris(R) Xe Graphics",
            "Intel(R) Arc(TM) Graphics",
            "Intel(R) Arc(TM) 140V GPU (16GB)",
            "AMD Radeon(TM) Graphics",
            "AMD Radeon 780M Graphics",
            "AMD Radeon 890M",
        ] {
            assert!(is_integrated(name), "{name}");
        }
        for name in [
            "Intel(R) Arc(TM) A770 Graphics",
            "Intel(R) Arc(TM) A370M Graphics",
            "Intel(R) Arc(TM) B580 Graphics",
            "AMD Radeon RX 7900 XTX",
            "AMD Radeon RX 7600M XT",
            "NVIDIA GeForce RTX 4090",
        ] {
            assert!(!is_integrated(name), "{name}");
        }
    }

    fn adapter(name: &str, vram_mb: u64) -> Adapter {
        Adapter {
            name: name.to_owned(),
            vram_mb,
        }
    }

    #[test]
    fn selects_strongest_adapter() {
        let p = select_strongest(
            &[
                adapter("Intel(R) UHD Graphics 770", 32768),
                adapter("NVIDIA GeForce RTX 3060", 12288),
            ],
            true,
            false,
        );
        assert_eq!(p.gpu_name, "NVIDIA GeForce RTX 3060");

        // Discrete beats integrated even when the APU reports more memory.
        let p = select_strongest(
            &[
                adapter("AMD Radeon RX 6600", 8192),
                adapter("AMD Radeon(TM) Graphics", 16384),
            ],
            false,
            false,
        );
        assert_eq!(p.gpu_name, "AMD Radeon RX 6600");

        let p = select_strongest(
            &[
                adapter("NVIDIA GeForce RTX 3090", 24576),
                adapter("NVIDIA GeForce RTX 4060", 8192),
            ],
            true,
            false,
        );
        assert_eq!(p.tier, GpuTier::NvidiaAdaFp8);
    }

    #[test]
    fn no_usable_adapter_is_cpu_only() {
        let p = select_strongest(
            &[adapter("Microsoft Basic Display Adapter", 0)],
            false,
            false,
        );
        assert_eq!(p.tier, GpuTier::CpuOnly);
        assert!(p.gpu_name.is_empty());
    }

    #[test]
    fn probes_local_hardware() {
        let p = probe_hardware();
        println!("{p:?}");
        assert!(p.probe_ms < 200, "probe took {} ms", p.probe_ms);
        assert!(!p.recommended_quant.is_empty());
        assert_eq!(p.gpu_name.is_empty(), p.tier == GpuTier::CpuOnly);
    }

    /// On a host whose NVIDIA driver reports an RTX 3080 (the dev box), the
    /// probe must find it with CUDA. Hosts without one, such as CI, skip this.
    #[cfg(target_os = "linux")]
    #[test]
    fn probes_local_rtx_3080() {
        let has_3080 = std::fs::read_dir("/proc/driver/nvidia/gpus")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| std::fs::read_to_string(e.path().join("information")).ok())
            .any(|info| info.contains("RTX 3080"));
        if !has_3080 {
            return;
        }
        let p = probe_hardware();
        println!("{p:?}");
        assert_eq!(p.gpu_name, "NVIDIA GeForce RTX 3080");
        if linux::has_cuda() {
            assert_eq!(p.tier, GpuTier::NvidiaCudaInt4);
            assert!(p.has_cuda_dll);
        } else {
            // Isolated Docker containers expose host /proc without mounting libcuda.so.1.
            assert_eq!(p.tier, GpuTier::GenericGpuVulkan);
            assert!(!p.has_cuda_dll);
        }
        assert!(p.hw_video_decode);
        assert!(p.vram_mb >= 10240, "vram {}", p.vram_mb);
        assert!(p.probe_ms < 200, "probe took {} ms", p.probe_ms);
    }
}
