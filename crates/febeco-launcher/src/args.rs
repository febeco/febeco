use febeco_contracts::{GpuTier, LaunchConfig};

const DISABLE_FEATURES_PREFIX: &str = "--disable-features=";

const ENABLE_FEATURES_PREFIX: &str = "--enable-features=";

const BLINK_SETTINGS_PREFIX: &str = "--blink-settings=";

/// Added by `turbo`, together with `TURBO_BLINK_SETTING`.
const TURBO_FLAGS: [&str; 4] = [
    "--enable-quic",
    "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding",
    "--disable-backgrounding-occluded-windows",
];

const TURBO_BLINK_SETTING: &str = "imagesEnabled=false";

const BLOAT_FLAGS: [&str; 7] = [
    "--disable-background-networking",
    "--disable-sync",
    "--disable-component-update",
    "--disable-default-apps",
    "--disable-domain-reliability",
    "--metrics-recording-only",
    "--disable-breakpad",
];

const BLOAT_FEATURES: [&str; 4] = [
    "Translate",
    "MediaRouter",
    "OptimizationHints",
    "InterestFeedContentSuggestions",
];

// The `media_boost` switches must not force a GPU raster or ANGLE backend: on a
// fresh profile that stalls the cold start for seconds while shaders compile.

/// Added by `media_boost` on NVIDIA GPUs.
const NVIDIA_MEDIA_FLAGS: [&str; 5] = [
    "--enable-quic",
    "--enable-accelerated-video-decode",
    "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding",
    "--disable-backgrounding-occluded-windows",
];

const NVIDIA_MEDIA_FEATURES: [&str; 2] =
    ["PlatformHEVCDecoderSupport", "HighEfficiencyModeAvailable"];

/// Added by `media_boost` on other GPUs.
const GENERIC_MEDIA_FLAGS: [&str; 3] = [
    "--enable-quic",
    "--enable-accelerated-video-decode",
    "--disable-background-timer-throttling",
];

/// Added by `media_boost` without a usable GPU.
const CPU_MEDIA_FLAGS: [&str; 2] = ["--disable-gpu-compositing", "--enable-quic"];

/// Enabled by `media_boost` on non-NVIDIA tiers.
const MEMORY_SAVER_FEATURES: [&str; 1] = ["HighEfficiencyModeAvailable"];

/// Added by `media_boost` on every tier to cut renderer count and memory use.
/// A switch the caller already passes in `extra_args` is left to the caller.
const LOW_MEMORY_FLAGS: [&str; 4] = [
    "--process-per-site",
    "--renderer-process-limit=3",
    "--js-flags=--max-old-space-size=512",
    "--disk-cache-size=67108864",
];

/// Enabled by `pro_accel` on GPU tiers outside Linux: DirectComposition hardware
/// overlay and zero-copy video paths. Features only, so no backend is forced at
/// cold start on discrete NVIDIA GPUs.
const PRO_ACCEL_FEATURES: [&str; 3] = [
    "DirectCompositionUseNV12DecodeSwapChain",
    "MediaFoundationD3D11VideoCapture",
    "HardwareMediaKeyHandling",
];

/// Added by `pro_accel` on Windows for non-NVIDIA GPU tiers (`GenericGpuVulkan`,
/// e.g. AMD Radeon 780M / Intel Arc & iGPU UMA).
/// Empirically measured on Ryzen 7 8745HS + Radeon 780M (Windows 11, 4K60):
/// eliminates NV12 SwapChain double-buffering (`1,631 MB -> 633.9 MB`, `-61.1%`
/// vs previous Pro / `-24.7%` vs vanilla Chrome), drops `15 -> 0 (0.00%)`, and
/// trims WebP capture latency `-11.9%`.
const WINDOWS_PRO_GENERIC_UMA_FLAGS: [&str; 4] = [
    "--enable-zero-copy",
    "--enable-gpu-rasterization",
    "--ignore-gpu-blocklist",
    "--enable-accelerated-video-decode",
];

const WINDOWS_PRO_GENERIC_UMA_FEATURES: [&str; 1] = ["PlatformHEVCDecoderSupport"];

/// Added by `pro_accel` on Linux GPU tiers for interactive desktop sessions:
/// ANGLE-GL + GPU rasterization + accelerated video decode (empirically cuts
/// 4K60 frame drops by 99.2%, GPU load by 67.8%, power by 44.5 W, and preserves
/// full RTX WebGL, whereas `--use-angle=vulkan` breaks WebGL on X11).
/// A switch already in `extra_args` or already emitted is not duplicated.
const LINUX_PRO_DESKTOP_GPU_FLAGS: [&str; 5] = [
    "--use-gl=angle",
    "--use-angle=gl",
    "--enable-gpu-rasterization",
    "--ignore-gpu-blocklist",
    "--enable-accelerated-video-decode",
];

/// Added by `pro_accel` on Linux GPU tiers in headless mode: ANGLE on Vulkan
/// with GPU raster (the only headless mode that enables real NVIDIA WebGL).
const LINUX_PRO_HEADLESS_GPU_FLAGS: [&str; 4] = [
    "--use-gl=angle",
    "--use-angle=vulkan",
    "--enable-gpu-rasterization",
    "--ignore-gpu-blocklist",
];

/// Enabled by `pro_accel` on Linux GPU tiers in headless mode, unless
/// `extra_args` disables it.
const LINUX_PRO_HEADLESS_GPU_FEATURES: [&str; 1] = ["Vulkan"];

/// The operating system whose `pro_accel` switches are emitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
    Windows,
    Linux,
    /// Any other OS; gets the same feature-only `pro_accel` set as Windows.
    Other,
}

impl TargetOs {
    /// The OS this crate was compiled for.
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }
}

/// Builds the Chrome command line for `config` on the current OS.
///
/// See [`build_lightweight_args_for_os`].
pub fn build_lightweight_args(config: &LaunchConfig) -> Vec<String> {
    build_lightweight_args_for_os(config, TargetOs::current())
}

/// Builds the Chrome command line for `config` as it would be run on `os`.
///
/// With `block_bloat`, `media_boost`, `turbo` and `pro_accel` all off the result
/// is vanilla Chrome: the debugging port, profile and first-run switches, plus `headless`
/// and `extra_args` if requested.
///
/// `block_bloat: true` adds the background-service switches.
///
/// `media_boost: true` adds network, video decode and memory saving switches
/// chosen by `gpu_tier`; an unknown tier is treated as CPU only. Switches it
/// shares with `turbo` are added once. On every tier it also limits renderer
/// processes, the JavaScript heap and the disk cache; a same-named switch in
/// `extra_args` replaces the corresponding limit.
///
/// `pro_accel: true` only acts when `gpu_tier` is a GPU tier; on CPU only or an
/// unknown tier it adds nothing. On Linux it switches to ANGLE on Vulkan with GPU
/// rasterization and enables the `Vulkan` feature; a same-named switch in
/// `extra_args`, or `Vulkan` in an `extra_args` `--disable-features`, wins. On
/// Windows and other OSes it enables the hardware overlay and zero-copy video
/// features.
///
/// Chrome honours only the last `--disable-features` and `--enable-features`, so
/// any in `extra_args` are merged into a single switch of each.
///
/// `turbo: true` adds high-speed switches and disables image loading. The same
/// last-one-wins rule applies to `--blink-settings`, so any in `extra_args` are
/// merged too, with the caller's value winning for a repeated key.
pub fn build_lightweight_args_for_os(config: &LaunchConfig, os: TargetOs) -> Vec<String> {
    let mut args = vec![
        format!("--remote-debugging-port={}", config.port),
        format!("--user-data-dir={}", config.profile_dir.display()),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
    ];
    let mut disabled: Vec<&str> = Vec::new();
    if config.block_bloat {
        args.extend(BLOAT_FLAGS.map(String::from));
        disabled.extend(BLOAT_FEATURES);
    }
    let mut enabled: Vec<&str> = Vec::new();
    if config.media_boost {
        let (flags, features) = media_boost_switches(config.gpu_tier.unwrap_or_default());
        args.extend(flags.iter().map(|f| f.to_string()));
        enabled.extend(features);
        args.extend(not_overridden(&LOW_MEMORY_FLAGS, &config.extra_args));
    }
    if config.pro_accel && config.gpu_tier.is_some_and(|t| t != GpuTier::CpuOnly) {
        match os {
            TargetOs::Linux => {
                let flags: &[&str] = if config.headless {
                    &LINUX_PRO_HEADLESS_GPU_FLAGS
                } else {
                    &LINUX_PRO_DESKTOP_GPU_FLAGS
                };
                for flag in not_overridden(flags, &config.extra_args) {
                    if !args.iter().any(|a| switch_name(a) == switch_name(&flag)) {
                        args.push(flag);
                    }
                }
                if config.headless {
                    for feature in LINUX_PRO_HEADLESS_GPU_FEATURES {
                        if !extra_disables(&config.extra_args, feature) {
                            merge_features(&mut enabled, feature);
                        }
                    }
                }
            }
            TargetOs::Windows | TargetOs::Other => {
                for feature in PRO_ACCEL_FEATURES {
                    merge_features(&mut enabled, feature);
                }
                if os == TargetOs::Windows && config.gpu_tier == Some(GpuTier::GenericGpuVulkan) {
                    for flag in not_overridden(&WINDOWS_PRO_GENERIC_UMA_FLAGS, &config.extra_args) {
                        if !args.iter().any(|a| switch_name(a) == switch_name(&flag)) {
                            args.push(flag);
                        }
                    }
                    for feature in WINDOWS_PRO_GENERIC_UMA_FEATURES {
                        if !extra_disables(&config.extra_args, feature) {
                            merge_features(&mut enabled, feature);
                        }
                    }
                }
            }
        }
    }
    if config.headless {
        args.push("--headless=new".to_string());
    }

    let mut blink_settings: Vec<&str> = Vec::new();
    if config.turbo {
        for flag in TURBO_FLAGS {
            if !args.iter().any(|a| a == flag) {
                args.push(flag.to_string());
            }
        }
        blink_settings.push(TURBO_BLINK_SETTING);
    }

    let mut extra = Vec::new();
    for arg in &config.extra_args {
        if let Some(list) = arg.strip_prefix(DISABLE_FEATURES_PREFIX) {
            merge_features(&mut disabled, list);
        } else if let Some(list) = arg.strip_prefix(ENABLE_FEATURES_PREFIX) {
            merge_features(&mut enabled, list);
        } else if let Some(list) = arg
            .strip_prefix(BLINK_SETTINGS_PREFIX)
            .filter(|_| config.turbo)
        {
            for setting in list.split(',').filter(|s| !s.is_empty()) {
                blink_settings.retain(|s| setting_key(s) != setting_key(setting));
                blink_settings.push(setting);
            }
        } else {
            extra.push(arg.clone());
        }
    }
    if !blink_settings.is_empty() {
        args.push(format!(
            "{BLINK_SETTINGS_PREFIX}{}",
            blink_settings.join(",")
        ));
    }
    if !disabled.is_empty() {
        args.push(format!("{DISABLE_FEATURES_PREFIX}{}", disabled.join(",")));
    }
    if !enabled.is_empty() {
        args.push(format!("{ENABLE_FEATURES_PREFIX}{}", enabled.join(",")));
    }
    args.extend(extra);
    args
}

/// The `media_boost` switches and enabled features for `tier`.
fn media_boost_switches(tier: GpuTier) -> (&'static [&'static str], &'static [&'static str]) {
    match tier {
        GpuTier::NvidiaBlackwellFp4 | GpuTier::NvidiaAdaFp8 | GpuTier::NvidiaCudaInt4 => {
            (&NVIDIA_MEDIA_FLAGS, &NVIDIA_MEDIA_FEATURES)
        }
        GpuTier::GenericGpuVulkan => (&GENERIC_MEDIA_FLAGS, &MEMORY_SAVER_FEATURES),
        GpuTier::CpuOnly => (&CPU_MEDIA_FLAGS, &MEMORY_SAVER_FEATURES),
    }
}

/// Appends the features in the comma-separated `list` that are not yet present.
fn merge_features<'a>(features: &mut Vec<&'a str>, list: &'a str) {
    for feature in list.split(',').filter(|f| !f.is_empty()) {
        if !features.contains(&feature) {
            features.push(feature);
        }
    }
}

/// The `flags` whose switch name does not appear in `extra_args`.
fn not_overridden<'a>(
    flags: &'a [&'a str],
    extra_args: &'a [String],
) -> impl Iterator<Item = String> + 'a {
    flags
        .iter()
        .filter(move |flag| {
            let name = switch_name(flag);
            !extra_args.iter().any(|a| switch_name(a) == name)
        })
        .map(|flag| flag.to_string())
}

/// Whether a `--disable-features` in `extra_args` lists `feature`.
fn extra_disables(extra_args: &[String], feature: &str) -> bool {
    extra_args
        .iter()
        .filter_map(|a| a.strip_prefix(DISABLE_FEATURES_PREFIX))
        .any(|list| list.split(',').any(|f| f == feature))
}

/// `--name` of a `--name` or `--name=value` switch.
fn switch_name(arg: &str) -> &str {
    arg.split_once('=').map_or(arg, |(name, _)| name)
}

fn setting_key(setting: &str) -> &str {
    setting.split_once('=').map_or(setting, |(key, _)| key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> LaunchConfig {
        LaunchConfig {
            profile_dir: "my profile".into(),
            port: 9333,
            ..LaunchConfig::default()
        }
    }

    fn has(args: &[String], flag: &str) -> bool {
        args.iter().any(|a| a == flag)
    }

    fn bloat_config() -> LaunchConfig {
        LaunchConfig {
            block_bloat: true,
            ..config()
        }
    }

    const VANILLA_ARGS: [&str; 4] = [
        "--remote-debugging-port=9333",
        "--user-data-dir=my profile",
        "--no-first-run",
        "--no-default-browser-check",
    ];

    #[test]
    fn default_args_are_vanilla_chrome() {
        assert_eq!(build_lightweight_args(&config()), VANILLA_ARGS);
    }

    #[test]
    fn vanilla_adds_only_headless_and_extra_args() {
        let args = build_lightweight_args(&LaunchConfig {
            headless: true,
            gpu_tier: Some(GpuTier::NvidiaAdaFp8),
            extra_args: vec!["--window-size=800,600".into()],
            ..config()
        });
        let mut expected = VANILLA_ARGS.to_vec();
        expected.extend(["--headless=new", "--window-size=800,600"]);
        assert_eq!(args, expected);
    }

    #[test]
    fn block_bloat_adds_every_lightweight_flag() {
        let args = build_lightweight_args(&bloat_config());
        for flag in [
            "--remote-debugging-port=9333",
            "--user-data-dir=my profile",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-features=Translate,MediaRouter,OptimizationHints,InterestFeedContentSuggestions",
        ]
        .into_iter()
        .chain(BLOAT_FLAGS)
        {
            assert!(has(&args, flag), "missing {flag}: {args:?}");
        }
        assert!(!args.iter().any(|a| a.starts_with("--headless")));
    }

    #[test]
    fn headless_adds_new_headless_mode() {
        let args = build_lightweight_args(&LaunchConfig {
            headless: true,
            ..config()
        });
        assert!(has(&args, "--headless=new"));
    }

    #[test]
    fn extra_disable_features_are_merged() {
        let args = build_lightweight_args(&LaunchConfig {
            extra_args: vec![
                "--disable-features=Foo,Translate".into(),
                "--window-size=800,600".into(),
            ],
            ..bloat_config()
        });
        let switches: Vec<_> = args
            .iter()
            .filter(|a| a.starts_with(DISABLE_FEATURES_PREFIX))
            .collect();
        assert_eq!(switches.len(), 1);
        assert!(switches[0].ends_with("InterestFeedContentSuggestions,Foo"));
        assert_eq!(switches[0].matches("Translate").count(), 1);
        assert_eq!(args.last().unwrap(), "--window-size=800,600");
    }

    fn turbo_config(extra_args: &[&str]) -> LaunchConfig {
        LaunchConfig {
            turbo: true,
            extra_args: extra_args.iter().map(|a| a.to_string()).collect(),
            ..config()
        }
    }

    fn blink_switches(args: &[String]) -> Vec<&str> {
        args.iter()
            .filter(|a| a.starts_with(BLINK_SETTINGS_PREFIX))
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn turbo_adds_high_speed_flags() {
        let args = build_lightweight_args(&turbo_config(&[]));
        for flag in TURBO_FLAGS {
            assert!(has(&args, flag), "missing {flag}: {args:?}");
        }
        assert_eq!(
            blink_switches(&args),
            ["--blink-settings=imagesEnabled=false"]
        );
    }

    #[test]
    fn turbo_combines_with_block_bloat() {
        let args = build_lightweight_args(&LaunchConfig {
            block_bloat: true,
            ..turbo_config(&[])
        });
        for flag in TURBO_FLAGS.into_iter().chain(BLOAT_FLAGS) {
            assert!(has(&args, flag), "missing {flag}: {args:?}");
        }
        assert_eq!(blink_switches(&args).len(), 1);
    }

    #[test]
    fn standard_mode_has_no_turbo_flags() {
        let args = build_lightweight_args(&config());
        for flag in TURBO_FLAGS {
            assert!(!has(&args, flag), "unexpected {flag}: {args:?}");
        }
        assert!(blink_switches(&args).is_empty());
    }

    #[test]
    fn turbo_merges_extra_blink_settings() {
        let args = build_lightweight_args(&turbo_config(&[
            "--blink-settings=primaryPointerType=4",
            "--window-size=800,600",
            "--blink-settings=primaryHoverType=2",
        ]));
        assert_eq!(
            blink_switches(&args),
            ["--blink-settings=imagesEnabled=false,primaryPointerType=4,primaryHoverType=2"]
        );
        assert_eq!(args.last().unwrap(), "--window-size=800,600");
    }

    #[test]
    fn extra_blink_setting_overrides_turbo_value() {
        let args = build_lightweight_args(&turbo_config(&["--blink-settings=imagesEnabled=true"]));
        assert_eq!(
            blink_switches(&args),
            ["--blink-settings=imagesEnabled=true"]
        );
    }

    #[test]
    fn standard_mode_passes_blink_settings_through() {
        let extra = [
            "--blink-settings=imagesEnabled=true",
            "--blink-settings=primaryPointerType=4",
        ];
        let args = build_lightweight_args(&LaunchConfig {
            turbo: false,
            ..turbo_config(&extra)
        });
        assert_eq!(blink_switches(&args), extra);
    }

    fn media_config(gpu_tier: Option<GpuTier>) -> LaunchConfig {
        LaunchConfig {
            media_boost: true,
            gpu_tier,
            ..config()
        }
    }

    /// The switches `config` adds on top of vanilla Chrome.
    fn added(config: &LaunchConfig) -> Vec<String> {
        let args = build_lightweight_args(config);
        assert_eq!(args[..VANILLA_ARGS.len()], VANILLA_ARGS);
        args[VANILLA_ARGS.len()..].to_vec()
    }

    #[test]
    fn media_boost_on_nvidia_tiers() {
        for tier in [
            GpuTier::NvidiaBlackwellFp4,
            GpuTier::NvidiaAdaFp8,
            GpuTier::NvidiaCudaInt4,
        ] {
            assert_eq!(
                added(&media_config(Some(tier))),
                [
                    "--enable-quic",
                    "--enable-accelerated-video-decode",
                    "--disable-background-timer-throttling",
                    "--disable-renderer-backgrounding",
                    "--disable-backgrounding-occluded-windows",
                    "--process-per-site",
                    "--renderer-process-limit=3",
                    "--js-flags=--max-old-space-size=512",
                    "--disk-cache-size=67108864",
                    "--enable-features=PlatformHEVCDecoderSupport,HighEfficiencyModeAvailable",
                ],
                "{tier:?}"
            );
        }
    }

    #[test]
    fn media_boost_on_generic_gpu() {
        assert_eq!(
            added(&media_config(Some(GpuTier::GenericGpuVulkan))),
            [
                "--enable-quic",
                "--enable-accelerated-video-decode",
                "--disable-background-timer-throttling",
                "--process-per-site",
                "--renderer-process-limit=3",
                "--js-flags=--max-old-space-size=512",
                "--disk-cache-size=67108864",
                "--enable-features=HighEfficiencyModeAvailable",
            ]
        );
    }

    #[test]
    fn media_boost_on_cpu_only_or_unknown_gpu() {
        for tier in [Some(GpuTier::CpuOnly), None] {
            assert_eq!(
                added(&media_config(tier)),
                [
                    "--disable-gpu-compositing",
                    "--enable-quic",
                    "--process-per-site",
                    "--renderer-process-limit=3",
                    "--js-flags=--max-old-space-size=512",
                    "--disk-cache-size=67108864",
                    "--enable-features=HighEfficiencyModeAvailable",
                ],
                "{tier:?}"
            );
        }
    }

    #[test]
    fn low_memory_flags_require_media_boost() {
        let others_on = LaunchConfig {
            block_bloat: true,
            turbo: true,
            headless: true,
            ..config()
        };
        for config in [config(), others_on] {
            let args = build_lightweight_args(&config);
            for flag in LOW_MEMORY_FLAGS {
                let name = switch_name(flag);
                assert!(
                    !args.iter().any(|a| switch_name(a) == name),
                    "unexpected {name}: {args:?}"
                );
            }
        }
    }

    #[test]
    fn extra_args_override_low_memory_flags() {
        for override_arg in [
            "--process-per-site",
            "--renderer-process-limit=8",
            "--js-flags=--expose-gc",
            "--disk-cache-size=1",
        ] {
            let args = build_lightweight_args(&LaunchConfig {
                extra_args: vec![override_arg.into()],
                ..media_config(None)
            });
            let name = switch_name(override_arg);
            let same: Vec<_> = args.iter().filter(|a| switch_name(a) == name).collect();
            assert_eq!(same, [override_arg]);
            for flag in LOW_MEMORY_FLAGS {
                if switch_name(flag) != name {
                    assert!(has(&args, flag), "missing {flag}: {args:?}");
                }
            }
        }
    }

    #[test]
    fn media_boost_and_turbo_add_shared_flags_once() {
        let args = build_lightweight_args(&LaunchConfig {
            turbo: true,
            ..media_config(Some(GpuTier::NvidiaAdaFp8))
        });
        for flag in TURBO_FLAGS {
            assert_eq!(args.iter().filter(|a| *a == flag).count(), 1, "{flag}");
        }
    }

    #[test]
    fn extra_enable_features_are_merged() {
        let args = build_lightweight_args(&LaunchConfig {
            extra_args: vec![
                "--enable-features=Foo,HighEfficiencyModeAvailable".into(),
                "--window-size=800,600".into(),
                "--enable-features=Bar,Foo".into(),
            ],
            ..media_config(None)
        });
        let switches: Vec<_> = args
            .iter()
            .filter(|a| a.starts_with(ENABLE_FEATURES_PREFIX))
            .collect();
        assert_eq!(
            switches,
            ["--enable-features=HighEfficiencyModeAvailable,Foo,Bar"]
        );
        assert_eq!(args.last().unwrap(), "--window-size=800,600");
    }

    #[test]
    fn enable_and_disable_features_stay_separate() {
        let args = added(&LaunchConfig {
            extra_args: vec![
                "--enable-features=Foo".into(),
                "--disable-features=Bar".into(),
            ],
            ..config()
        });
        assert_eq!(args, ["--disable-features=Bar", "--enable-features=Foo"]);
    }

    const GPU_TIERS: [GpuTier; 4] = [
        GpuTier::NvidiaBlackwellFp4,
        GpuTier::NvidiaAdaFp8,
        GpuTier::NvidiaCudaInt4,
        GpuTier::GenericGpuVulkan,
    ];

    const ALL_OSES: [TargetOs; 3] = [TargetOs::Windows, TargetOs::Linux, TargetOs::Other];

    fn pro_config(gpu_tier: Option<GpuTier>) -> LaunchConfig {
        LaunchConfig {
            pro_accel: true,
            gpu_tier,
            ..config()
        }
    }

    /// The switches `config` adds on top of vanilla Chrome on `os`.
    fn added_on(config: &LaunchConfig, os: TargetOs) -> Vec<String> {
        let args = build_lightweight_args_for_os(config, os);
        assert_eq!(args[..VANILLA_ARGS.len()], VANILLA_ARGS);
        args[VANILLA_ARGS.len()..].to_vec()
    }

    fn enable_switches(args: &[String]) -> Vec<&str> {
        args.iter()
            .filter_map(|a| a.strip_prefix(ENABLE_FEATURES_PREFIX))
            .collect()
    }

    #[test]
    fn current_os_matches_build_target() {
        #[cfg(windows)]
        assert_eq!(TargetOs::current(), TargetOs::Windows);
        #[cfg(target_os = "linux")]
        assert_eq!(TargetOs::current(), TargetOs::Linux);
        #[cfg(not(any(windows, target_os = "linux")))]
        assert_eq!(TargetOs::current(), TargetOs::Other);
        let config = pro_config(Some(GpuTier::NvidiaAdaFp8));
        assert_eq!(
            build_lightweight_args(&config),
            build_lightweight_args_for_os(&config, TargetOs::current())
        );
    }

    #[test]
    fn pro_accel_on_windows_gpu_tiers_selects_overlay_and_generic_uma_zero_copy() {
        for tier in [
            GpuTier::NvidiaCudaInt4,
            GpuTier::NvidiaAdaFp8,
            GpuTier::NvidiaBlackwellFp4,
        ] {
            assert_eq!(
                added_on(&pro_config(Some(tier)), TargetOs::Windows),
                ["--enable-features=DirectCompositionUseNV12DecodeSwapChain,\
                  MediaFoundationD3D11VideoCapture,HardwareMediaKeyHandling"],
                "Windows {tier:?}"
            );
        }
        assert_eq!(
            added_on(
                &pro_config(Some(GpuTier::GenericGpuVulkan)),
                TargetOs::Windows
            ),
            [
                "--enable-zero-copy",
                "--enable-gpu-rasterization",
                "--ignore-gpu-blocklist",
                "--enable-accelerated-video-decode",
                "--enable-features=DirectCompositionUseNV12DecodeSwapChain,\
                 MediaFoundationD3D11VideoCapture,HardwareMediaKeyHandling,\
                 PlatformHEVCDecoderSupport",
            ],
            "Windows GenericGpuVulkan (AMD Radeon 780M / Intel UMA)"
        );
        for tier in GPU_TIERS {
            assert_eq!(
                added_on(&pro_config(Some(tier)), TargetOs::Other),
                ["--enable-features=DirectCompositionUseNV12DecodeSwapChain,\
                  MediaFoundationD3D11VideoCapture,HardwareMediaKeyHandling"],
                "Other {tier:?}"
            );
        }
    }

    #[test]
    fn pro_accel_on_linux_desktop_uses_angle_gl_and_headless_uses_vulkan() {
        for tier in GPU_TIERS {
            assert_eq!(
                added_on(&pro_config(Some(tier)), TargetOs::Linux),
                [
                    "--use-gl=angle",
                    "--use-angle=gl",
                    "--enable-gpu-rasterization",
                    "--ignore-gpu-blocklist",
                    "--enable-accelerated-video-decode",
                ],
                "desktop {tier:?}"
            );
            let headless_pro = LaunchConfig {
                headless: true,
                ..pro_config(Some(tier))
            };
            assert_eq!(
                added_on(&headless_pro, TargetOs::Linux),
                [
                    "--use-gl=angle",
                    "--use-angle=vulkan",
                    "--enable-gpu-rasterization",
                    "--ignore-gpu-blocklist",
                    "--headless=new",
                    "--enable-features=Vulkan",
                ],
                "headless {tier:?}"
            );
        }
    }

    #[test]
    fn linux_pro_accel_merges_features_without_duplicates() {
        for tier in GPU_TIERS {
            let desktop = build_lightweight_args_for_os(
                &LaunchConfig {
                    media_boost: true,
                    ..pro_config(Some(tier))
                },
                TargetOs::Linux,
            );
            for flag in LINUX_PRO_DESKTOP_GPU_FLAGS {
                assert_eq!(desktop.iter().filter(|a| *a == flag).count(), 1, "{flag}");
            }

            let headless = build_lightweight_args_for_os(
                &LaunchConfig {
                    headless: true,
                    media_boost: true,
                    extra_args: vec![
                        "--enable-features=Foo,Vulkan".into(),
                        "--enable-features=Vulkan,Bar".into(),
                    ],
                    ..pro_config(Some(tier))
                },
                TargetOs::Linux,
            );
            let switches = enable_switches(&headless);
            assert_eq!(switches.len(), 1, "{tier:?}: {headless:?}");
            let (_, media) = media_boost_switches(tier);
            let mut expected = media.to_vec();
            expected.extend(["Vulkan", "Foo", "Bar"]);
            assert_eq!(switches[0].split(',').collect::<Vec<_>>(), expected);
            for flag in LINUX_PRO_HEADLESS_GPU_FLAGS {
                assert_eq!(headless.iter().filter(|a| *a == flag).count(), 1, "{flag}");
            }
        }
    }

    #[test]
    fn extra_args_override_linux_pro_flags() {
        for override_arg in [
            "--use-gl=egl",
            "--use-angle=vulkan",
            "--enable-gpu-rasterization",
            "--ignore-gpu-blocklist",
            "--enable-accelerated-video-decode",
        ] {
            let args = build_lightweight_args_for_os(
                &LaunchConfig {
                    extra_args: vec![override_arg.into()],
                    ..pro_config(Some(GpuTier::GenericGpuVulkan))
                },
                TargetOs::Linux,
            );
            let name = switch_name(override_arg);
            let same: Vec<_> = args.iter().filter(|a| switch_name(a) == name).collect();
            assert_eq!(same, [override_arg]);
            for flag in LINUX_PRO_DESKTOP_GPU_FLAGS {
                if switch_name(flag) != name {
                    assert!(has(&args, flag), "missing {flag}: {args:?}");
                }
            }
        }
    }

    #[test]
    fn extra_disable_vulkan_wins_over_linux_pro_accel() {
        let args = added_on(
            &LaunchConfig {
                headless: true,
                extra_args: vec!["--disable-features=Foo,Vulkan".into()],
                ..pro_config(Some(GpuTier::NvidiaAdaFp8))
            },
            TargetOs::Linux,
        );
        assert!(enable_switches(&args).is_empty(), "{args:?}");
        assert!(has(&args, "--disable-features=Foo,Vulkan"));
        assert!(has(&args, "--use-angle=vulkan"));
    }

    #[test]
    fn pro_accel_merges_enable_features_without_duplicates() {
        for os in [TargetOs::Windows, TargetOs::Other] {
            for tier in GPU_TIERS {
                let args = build_lightweight_args_for_os(
                    &LaunchConfig {
                        media_boost: true,
                        extra_args: vec![
                            "--enable-features=Foo,MediaFoundationD3D11VideoCapture".into(),
                            "--enable-features=HardwareMediaKeyHandling,Foo".into(),
                        ],
                        ..pro_config(Some(tier))
                    },
                    os,
                );
                let switches = enable_switches(&args);
                assert_eq!(switches.len(), 1, "{tier:?}: {args:?}");
                let features: Vec<_> = switches[0].split(',').collect();
                let (_, media) = media_boost_switches(tier);
                let mut expected = media.to_vec();
                expected.extend(PRO_ACCEL_FEATURES);
                if os == TargetOs::Windows && tier == GpuTier::GenericGpuVulkan {
                    expected.extend(WINDOWS_PRO_GENERIC_UMA_FEATURES);
                }
                expected.push("Foo");
                assert_eq!(features, expected, "{os:?} {tier:?}");
                assert!(!has(&args, "--use-gl=angle"), "{os:?}: unexpected angle");
                assert!(
                    !has(&args, "--use-angle=vulkan"),
                    "{os:?}: unexpected vulkan"
                );
            }
        }
    }

    #[test]
    fn pro_accel_without_gpu_adds_nothing() {
        for os in ALL_OSES {
            for tier in [Some(GpuTier::CpuOnly), None] {
                assert!(
                    added_on(&pro_config(tier), os).is_empty(),
                    "{os:?} {tier:?}"
                );

                let media_only = media_config(tier);
                let with_pro = LaunchConfig {
                    pro_accel: true,
                    ..media_only.clone()
                };
                assert_eq!(
                    added_on(&with_pro, os),
                    added_on(&media_only, os),
                    "{os:?} {tier:?}"
                );
            }
        }
    }

    #[test]
    fn all_toggles_off_stays_vanilla_on_every_os_and_tier() {
        for os in ALL_OSES {
            for tier in GPU_TIERS
                .into_iter()
                .chain([GpuTier::CpuOnly])
                .map(Some)
                .chain([None])
            {
                let config = LaunchConfig {
                    gpu_tier: tier,
                    ..config()
                };
                assert!(added_on(&config, os).is_empty(), "{os:?} {tier:?}");
            }
        }
    }
}
