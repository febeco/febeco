use std::collections::HashMap;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use base64::Engine as _;

use clap::{Parser, Subcommand};
use febeco_accel::{resolve_accel, run_overlapped};
use febeco_contracts::{
    AccelProfileFlags, BrowserBackend, FebecoError, FebecoResult, GpuFrameHandle, LaunchConfig,
    LoadMode, RouterMode,
};
use febeco_engine::CdpEngine;
use febeco_hw::probe_hardware;
use febeco_launcher::{launch, RunningBrowser, WarmChromePool, WarmPoolConfig};
use febeco_mcp::McpServer;
use febeco_proactive::{evaluate_proactive, ScreenContext};
use febeco_router::MoeRouter;
use serde::Serialize;
use tracing_subscriber::EnvFilter;

mod bench_capture;
mod local_cli;
mod memory_guard;
mod settings;
mod updater;

#[derive(Parser)]
#[command(
    name = "febeco",
    version,
    about = "Febeco Browser — ultra-lightweight Rust Chrome runtime, CDP engine, and MCP server"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Launch Chrome (vanilla by default; opt-in toggles for bloat/media/turbo/pro-accel)
    Start {
        /// Preferred CDP port (auto-selects a free port starting at 9222 if omitted)
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        profile: Option<PathBuf>,
        #[arg(long)]
        inherit: Option<PathBuf>,
        #[arg(long)]
        chrome: Option<PathBuf>,
        #[arg(long)]
        headless: bool,
        /// Opt-in toggle: disable Chrome background bloat/telemetry flags
        #[arg(long)]
        block_bloat: bool,
        /// Opt-in toggle: GPU-tier hardware video decode + Naver/YouTube telemetry blocking
        #[arg(long)]
        media_boost: bool,
        /// Opt-in toggle: Turbo fast-load mode (DCL + image/font blocking)
        #[arg(long)]
        turbo: bool,
        /// Pro subscribers only: GPU acceleration (ignored without an active Pro license)
        #[arg(long, hide = true)]
        pro_accel: bool,
        /// Disable Febeco branding extension & taskbar icon overlay
        #[arg(long)]
        no_branding: bool,
        /// Lock every tab to the Pure expert (default is Auto MoE per-tab routing)
        #[arg(long)]
        pure: bool,
        /// Optional URLs to open (used when invoked as the OS default browser)
        #[arg(value_name = "URL")]
        urls: Vec<String>,
    },
    /// Run native Rust MCP server over stdio (JSON-RPC 2.0)
    Mcp {
        /// CDP port (uses active Febeco port or 9222 if omitted)
        #[arg(long)]
        port: Option<u16>,
        /// Auto-launch Chrome if CDP port is not already listening
        #[arg(long)]
        auto_launch: bool,
        #[arg(long)]
        profile: Option<PathBuf>,
        #[arg(long)]
        inherit: Option<PathBuf>,
        #[arg(long)]
        chrome: Option<PathBuf>,
        #[arg(long)]
        headless: bool,
        /// Opt-in toggle: disable Chrome background bloat flags on auto-launch
        #[arg(long)]
        block_bloat: bool,
        /// Opt-in toggle: GPU-tier hardware video decode + Naver/YouTube telemetry blocking
        #[arg(long)]
        media_boost: bool,
        /// Opt-in toggle: Turbo fast-load mode
        #[arg(long)]
        turbo: bool,
        /// Opt-in toggle: dynamically load Pro acceleration DLL
        #[arg(long)]
        pro_accel: bool,
        #[arg(long)]
        no_tracker_block: bool,
        /// Persistent local Context Vault file (default: FEBECO_VAULT_PATH, then
        /// $HOME/.local/share/febeco/context_vault.json or %LOCALAPPDATA%\Febeco\context_vault.json)
        #[arg(long)]
        vault_path: Option<PathBuf>,
    },
    /// Classify an agent action with the Action Firewall and print masked JSON
    SafetyCheck {
        /// Page URL the action happens on (or the navigation target)
        #[arg(long)]
        url: String,
        /// Action kind: navigate, click, type, submit, send_mail, deploy, ...
        #[arg(long)]
        action: String,
        /// Accessible name / button text of the target element
        #[arg(long)]
        label: Option<String>,
        /// Text being typed or submitted (never echoed unmasked)
        #[arg(long)]
        text: Option<String>,
        /// HTML input type or autocomplete token (password, one-time-code, cc-number, ...)
        #[arg(long)]
        field_type: Option<String>,
    },
    /// Print the local Context Vault path and record counts (no record content)
    VaultStatus {
        /// Vault file (default: FEBECO_VAULT_PATH, then the platform default)
        #[arg(long)]
        vault_path: Option<PathBuf>,
    },
    /// Probe local GPU hardware tier and Pro DLL acceleration plugin status
    Hw {
        /// Test resolving the Pro acceleration DLL toggle
        #[arg(long)]
        pro_accel: bool,
        /// Optional directory containing febeco_accel_pro.dll
        #[arg(long)]
        plugin_dir: Option<PathBuf>,
    },
    /// Run Pro DLL ABI v2 zero-copy + CPU-GPU overlap + proactive suggestion benchmark
    ProBench {
        /// Directory containing febeco_accel_pro.dll (defaults to %LOCALAPPDATA%\febeco\plugins)
        #[arg(long)]
        plugin_dir: Option<PathBuf>,
        /// Sample URL to evaluate proactive screen suggestion
        #[arg(long, default_value = "https://mail.google.com/mail/u/0/#inbox")]
        url: String,
        /// Number of inference iterations
        #[arg(long, default_value_t = 10)]
        iters: usize,
        /// Optional JSON output path
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Benchmark Pro DLL GPU frame encoding (JPEG/WebP/PNG and Dirty-Rect skip)
    BenchCapture {
        /// Timed encodes per case, after one untimed warm-up
        #[arg(long, default_value_t = 5)]
        iters: usize,
        /// Directory containing febeco_accel_pro.dll (defaults to %LOCALAPPDATA%\febeco\plugins)
        #[arg(long)]
        plugin_dir: Option<PathBuf>,
        /// Optional JSON output path
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Trim chrome.exe/febeco.exe working sets and print memory guard stats as JSON
    BenchMemory {
        /// Optional JSON output path
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Inspect browser RSS, trim working sets, and optionally discard idle tabs via CDP
    MemoryGuard {
        /// Optional CDP port to connect and discard idle tabs when policy triggers (or --force)
        #[arg(long)]
        port: Option<u16>,
        /// RSS threshold in MB above which idle tabs become eligible for discard
        #[arg(long, default_value_t = memory_guard::DEFAULT_IDLE_DISCARD_THRESHOLD_MB)]
        threshold_mb: f64,
        /// Trigger idle-tab discard even below threshold when --port is given
        #[arg(long)]
        force: bool,
        /// Only trim/sample browser memory without touching CDP
        #[arg(long)]
        trim_only: bool,
    },
    /// Benchmark or dry-run plan a WarmChromePool across concurrent URLs
    BenchPool {
        /// Number of warm Chrome slots (defaults to recommended_pool_size for host CPUs)
        #[arg(long)]
        pool_size: Option<usize>,
        /// Base CDP port for slot 0; slot i uses base_port + i
        #[arg(long, default_value_t = 9440)]
        base_port: u16,
        /// Launch Chrome in headless mode (default true)
        #[arg(
            long,
            default_value_t = true,
            num_args = 0..=1,
            default_missing_value = "true"
        )]
        headless: bool,
        /// Opt-in toggle: enable Pro acceleration DLL on pool slots
        #[arg(long)]
        pro_accel: bool,
        /// Print planned WarmPoolConfig and PoolSlotPlan JSON without launching Chrome
        #[arg(long)]
        dry_run: bool,
        /// Comma-separated or repeated URLs to dispatch across the pool
        #[arg(long)]
        urls: Vec<String>,
    },
    /// Check CDP connectivity and tab summary
    Status {
        /// CDP port (uses active Febeco port or 9222 if omitted)
        #[arg(long)]
        port: Option<u16>,
    },
    /// Benchmark Vanilla Chrome vs Febeco media_boost toggle on Naver & YouTube
    BenchMedia {
        #[arg(
            long,
            default_value = "https://www.naver.com,https://news.naver.com,https://www.youtube.com"
        )]
        urls: String,
        #[arg(long, default_value_t = 2)]
        runs: usize,
        #[arg(long)]
        chrome: Option<PathBuf>,
        #[arg(long, default_value_t = true)]
        headless: bool,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Benchmark Vanilla Chrome vs Febeco (startup, page loads, agent workflow)
    Bench {
        /// Comma-separated URLs to benchmark
        #[arg(
            long,
            default_value = "https://example.com,https://news.ycombinator.com,https://en.wikipedia.org/wiki/Rust_(programming_language)"
        )]
        urls: String,
        #[arg(long, default_value_t = 2)]
        runs: usize,
        #[arg(long)]
        chrome: Option<PathBuf>,
        #[arg(long, default_value_t = true)]
        headless: bool,
        /// Write JSON benchmark report to path
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Check for updates or download and apply the latest Febeco release
    Update {
        /// Only check release metadata without downloading
        #[arg(long)]
        check: bool,
        /// Download, SHA-256 verify, and apply the latest release
        #[arg(long)]
        apply: bool,
    },
    /// View or update local Febeco privacy/opt-in settings
    Settings {
        /// Enable or disable strictly anonymized performance telemetry opt-in
        #[arg(long)]
        telemetry_opt_in: Option<bool>,
    },
    /// Manage server-gated Febeco Pro license, curated rules, and native GPU plugin
    Pro {
        /// Activate a Pro license key against the Febeco API and sync Pro assets
        #[arg(long)]
        activate: Option<String>,
        /// Clear locally stored Pro license credentials
        #[arg(long)]
        clear: bool,
    },
    /// Send a single anonymized performance telemetry sample (no-op unless opted in)
    TelemetrySend {
        #[arg(long, default_value = "auto_moe")]
        mode: String,
    },
}

fn febeco_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("febeco")
}

fn default_profile_dir() -> PathBuf {
    febeco_data_dir().join("profile")
}

fn active_port_file() -> PathBuf {
    febeco_data_dir().join("active-port.txt")
}

fn pick_available_port(preferred: u16) -> FebecoResult<u16> {
    for p in preferred..=preferred.saturating_add(100) {
        if TcpListener::bind((Ipv4Addr::LOCALHOST, p)).is_ok() {
            return Ok(p);
        }
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    Ok(listener.local_addr()?.port())
}

fn read_active_port() -> u16 {
    std::fs::read_to_string(active_port_file())
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .unwrap_or(9222)
}

/// The DevTools port of a browser that already runs on `profile`, read from
/// Chromium's `SingletonLock` (`<host>-<pid>`) and that process's command line
/// on Linux, or from the process list on Windows.
fn running_profile_browser(profile: &Path) -> Option<(u32, Option<u16>)> {
    #[cfg(target_os = "linux")]
    {
        let target = std::fs::read_link(profile.join("SingletonLock")).ok()?;
        let pid: u32 = target.to_str()?.rsplit('-').next()?.parse().ok()?;
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        // Chromium rewrites its process title, so arguments may be joined by
        // spaces rather than NULs: search the whole text.
        let text = String::from_utf8_lossy(&cmdline);
        let port = text
            .split(['\0', ' '])
            .find_map(|a| a.strip_prefix("--remote-debugging-port="))
            .and_then(|v| v.parse().ok());
        Some((pid, port))
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let script = "Get-CimInstance Win32_Process -Filter \"Name='febeco-runtime.exe' OR Name='chrome.exe'\" | ForEach-Object { \"$($_.ProcessId)`t$($_.CommandLine)\" }";
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .creation_flags(0x0800_0000)
            .output()
            .ok()?;
        let want = profile.to_string_lossy().to_lowercase();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|line| {
                let (pid, cmd) = line.split_once('\t')?;
                let lower = cmd.to_lowercase();
                if lower.contains("--type=") || !lower.contains(&format!("--user-data-dir={want}"))
                {
                    return None;
                }
                let port = cmd
                    .split([' ', '"'])
                    .find_map(|a| a.strip_prefix("--remote-debugging-port="))
                    .and_then(|v| v.parse().ok());
                Some((pid.trim().parse().ok()?, port))
            })
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = profile;
        None
    }
}

fn process_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        // Found by a live process listing a moment ago.
        let _ = pid;
        true
    }
}

/// The port of the live Febeco browser: the recorded active port when it
/// answers, otherwise the port of the browser holding `profile` (and the
/// record is corrected). A stale record used to make every MCP start launch a
/// second browser on the same profile, which Chromium turns into a new window.
async fn live_browser_port(profile: &Path) -> u16 {
    let recorded = read_active_port();
    if CdpEngine::connect(recorded).await.is_ok() {
        return recorded;
    }
    if let Some((_, Some(port))) = running_profile_browser(profile) {
        if port != recorded && CdpEngine::connect(port).await.is_ok() {
            write_active_port(port);
            return port;
        }
    }
    recorded
}

fn write_active_port(port: u16) {
    let path = active_port_file();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, port.to_string());
}

fn find_branding_extension_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("extension"));
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join("share").join("febeco").join("extension"));
                if let Some(grand) = parent.parent() {
                    candidates.push(grand.join("extension"));
                }
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        candidates.push(
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("febeco")
                .join("extension"),
        );
    }
    #[cfg(target_os = "linux")]
    candidates.push(PathBuf::from("/usr/share/febeco/extension"));
    candidates.push(febeco_data_dir().join("extension"));
    candidates.push(PathBuf::from("extension"));
    candidates
        .into_iter()
        .find(|d| d.join("manifest.json").is_file())
        .map(|d| std::fs::canonicalize(&d).unwrap_or(d))
}

fn find_branding_icon_path() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("assets").join("febeco.ico"));
            if let Some(grand) = dir.parent().and_then(|p| p.parent()) {
                candidates.push(grand.join("assets").join("febeco.ico"));
            }
        }
    }
    candidates.push(PathBuf::from("assets").join("febeco.ico"));
    candidates.into_iter().find(|p| p.is_file())
}

fn path_to_file_url(path: &Path) -> Option<String> {
    let abs = std::fs::canonicalize(path).ok()?;
    let s = abs.to_string_lossy();
    let cleaned = s.strip_prefix(r"\\?\").unwrap_or(&s).replace('\\', "/");
    Some(format!("file:///{cleaned}"))
}

fn build_badge_injection_js(ext_dir: &Path) -> Option<String> {
    let orb_bytes = std::fs::read(ext_dir.join("assets").join("orb_48.png")).ok()?;
    let orb_b64 = base64::engine::general_purpose::STANDARD.encode(orb_bytes);
    let data_uri = format!("data:image/png;base64,{orb_b64}");
    Some(format!(
        r#"(() => {{
  if (window.top !== window.self) return false;
  if (document.getElementById('febeco-brand-badge-host')) return true;
  const KEY = 'febeco_badge_compact_v1';
  const host = document.createElement('div');
  host.id = 'febeco-brand-badge-host';
  host.style.cssText = 'position:fixed;inset:0;z-index:2147483647;pointer-events:none;margin:0;padding:0;line-height:0;';
  const shadow = host.attachShadow({{ mode: 'closed' }});
  const style = document.createElement('style');
  style.textContent = `
    .glow-frame {{ position:fixed;inset:0;pointer-events:none;box-sizing:border-box;opacity:0;transition:opacity .25s ease,box-shadow .25s ease; }}
    .glow-frame.working {{ opacity:1;box-shadow:inset 0 0 0 5px rgba(56,189,248,0.96),inset 0 0 22px rgba(59,130,246,0.62),inset 0 0 48px rgba(37,99,235,0.34);animation:febeco-cobalt 2.0s ease-in-out infinite; }}
    .glow-frame.needs-human {{ opacity:1;box-shadow:inset 0 0 0 5px rgba(251,146,60,0.96),inset 0 0 24px rgba(249,115,22,0.62),inset 0 0 48px rgba(234,88,12,0.34);animation:febeco-amber 1.5s ease-in-out infinite; }}
    @keyframes febeco-cobalt {{ 50% {{ box-shadow:inset 0 0 0 5px rgba(59,130,246,0.78),inset 0 0 14px rgba(56,189,248,0.35),inset 0 0 32px rgba(59,130,246,0.18); }} }}
    @keyframes febeco-amber {{ 50% {{ box-shadow:inset 0 0 0 5px rgba(249,115,22,0.72),inset 0 0 14px rgba(251,146,60,0.32),inset 0 0 32px rgba(249,115,22,0.16); }} }}
    .bar {{ position:fixed;top:10px;left:10px;display:inline-flex;align-items:center;gap:6px;pointer-events:auto; }}
    .badge {{
      display:inline-flex;align-items:center;gap:7px;height:28px;padding:0 11px 0 6px;
      border-radius:999px;background:rgba(11,14,24,0.82);backdrop-filter:blur(12px);
      -webkit-backdrop-filter:blur(12px);border:1px solid rgba(99,179,255,0.28);
      box-shadow:0 4px 16px rgba(0,0,0,0.35),inset 0 1px 0 rgba(255,255,255,0.08);
      color:#f0f6ff;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,"Malgun Gothic",sans-serif;
      font-size:12.5px;font-weight:600;letter-spacing:0.03em;cursor:pointer;user-select:none;
      opacity:0.76;transition:opacity .18s ease,transform .18s ease,padding .18s ease,border-color .18s ease;
    }}
    .badge:hover {{ opacity:1;border-color:rgba(115,210,255,0.65);transform:translateY(-1px); }}
    .badge.compact {{ padding:0 5px;gap:0;opacity:0.52; }}
    .badge.compact:hover {{ opacity:0.96; }}
    .badge.compact .label,.badge.compact .caret {{ display:none; }}
    .caret {{ font-size:9px;color:rgba(186,224,255,0.78);line-height:1;margin-left:-2px;transition:transform .16s ease; }}
    .badge[aria-expanded="true"] .caret {{ transform:rotate(180deg); }}
    .mode-menu {{
      position:fixed;top:44px;left:10px;min-width:232px;padding:6px;border-radius:14px;
      background:rgba(11,15,28,0.94);backdrop-filter:blur(18px);-webkit-backdrop-filter:blur(18px);
      border:1px solid rgba(99,179,255,0.34);box-shadow:0 14px 36px rgba(0,0,0,0.55),inset 0 1px 0 rgba(255,255,255,0.08);
      display:none;flex-direction:column;gap:3px;pointer-events:auto;
      font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,"Malgun Gothic",sans-serif;
    }}
    .mode-menu.open {{ display:flex; }}
    .mode-header {{ padding:4px 8px 6px;font-size:11px;font-weight:700;letter-spacing:0.04em;color:rgba(148,197,255,0.85);border-bottom:1px solid rgba(148,163,184,0.16);margin-bottom:2px; }}
    .mode-item {{ display:flex;align-items:center;gap:9px;width:100%;padding:7px 9px;border-radius:9px;border:1px solid transparent;background:transparent;color:#e6f0ff;text-align:left;cursor:pointer;transition:background .14s ease,border-color .14s ease; }}
    .mode-item:hover {{ background:rgba(56,189,248,0.14);border-color:rgba(56,189,248,0.3); }}
    .mode-item.active {{ background:rgba(59,130,246,0.22);border-color:rgba(96,165,250,0.65); }}
    .mode-dot {{ width:8px;height:8px;border-radius:50%;flex-shrink:0; }}
    .mode-meta {{ display:flex;flex-direction:column;gap:2px;flex:1;min-width:0; }}
    .mode-name {{ font-size:12.5px;font-weight:700;color:#f8fbff;line-height:1.15; }}
    .mode-desc {{ font-size:10.5px;color:rgba(191,219,254,0.72);line-height:1.2; }}
    .mode-check {{ font-size:12px;font-weight:700;color:#38bdf8;opacity:0;width:14px;text-align:right; }}
    .mode-item.active .mode-check {{ opacity:1; }}
    .mode-sep {{ height:1px;background:rgba(148,163,184,0.16);margin:3px 4px; }}
    .mode-util {{ display:flex;align-items:center;justify-content:space-between;width:100%;padding:6px 9px;border-radius:8px;border:none;background:transparent;color:rgba(203,213,225,0.84);font-size:11.5px;font-weight:600;cursor:pointer; }}
    .mode-util:hover {{ background:rgba(148,163,184,0.14);color:#fff; }}
    .badge.working {{ opacity:0.98;border-color:rgba(59,130,246,0.95);box-shadow:0 0 16px rgba(59,130,246,0.65); }}
    .badge.needs-human {{ opacity:1;border-color:#f97316;box-shadow:0 0 16px rgba(249,115,22,0.85); }}
    .badge.needs-human .label {{ background:none;color:#fed7aa; }}
    .badge.compact.working,.badge.compact.needs-human {{ padding:0 11px 0 6px;gap:7px; }}
    .badge.compact.working .label,.badge.compact.needs-human .label {{ display:inline; }}
    .ctrl-btn {{ display:none;align-items:center;height:28px;padding:0 11px;border-radius:999px;border:1px solid transparent;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,"Malgun Gothic",sans-serif;font-size:12px;font-weight:700;cursor:pointer;user-select:none;box-shadow:0 4px 14px rgba(0,0,0,0.38); }}
    .ctrl-btn.take {{ display:inline-flex;background:linear-gradient(135deg,#f97316 0%,#ea580c 100%);color:#fff; }}
    .ctrl-btn.give {{ display:inline-flex;background:linear-gradient(135deg,#3b82f6 0%,#2563eb 100%);color:#fff; }}
    .fw-badge {{ display:none;align-items:center;height:28px;padding:0 11px;border-radius:999px;border:1px solid transparent;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,"Malgun Gothic",sans-serif;font-size:12px;font-weight:700;line-height:1;user-select:none;box-shadow:0 4px 14px rgba(0,0,0,0.38); }}
    .fw-badge.require-approval {{ display:inline-flex;background:rgba(120,53,15,0.92);color:#fde68a;border-color:rgba(251,191,36,0.85); }}
    .fw-badge.blocked {{ display:inline-flex;background:rgba(127,29,29,0.94);color:#fecaca;border-color:rgba(248,113,113,0.9); }}
    @media (prefers-reduced-motion: reduce) {{ .glow-frame.working,.glow-frame.needs-human {{ animation:none; }} }}
    .orb {{ width:18px;height:18px;border-radius:50%;object-fit:cover;display:block;box-shadow:0 0 8px rgba(72,198,255,0.55); }}
    .label {{ background:linear-gradient(90deg,#e8f5ff 0%,#7ad7ff 60%,#a58bff 100%);-webkit-background-clip:text;background-clip:text;color:transparent;line-height:1; }}
  `;
  const glowFrame = document.createElement('div');
  glowFrame.className = 'glow-frame';
  const bar = document.createElement('div');
  bar.className = 'bar';
  const badge = document.createElement('button');
  badge.type = 'button';
  badge.className = 'badge';
  badge.setAttribute('aria-haspopup', 'menu');
  badge.setAttribute('aria-expanded', 'false');
  const TITLE = 'Febeco Browser — 클릭하여 모드 선택 (Auto MoE / Pure / Media / Social / Turbo)';
  badge.title = TITLE;
  try {{ if (window.localStorage.getItem(KEY) === '1') badge.classList.add('compact'); }} catch (_) {{}}
  const img = document.createElement('img');
  img.className = 'orb';
  img.src = '{data_uri}';
  img.alt = 'Febeco';
  const label = document.createElement('span');
  label.className = 'label';
  label.textContent = 'febeco';
  const caret = document.createElement('span');
  caret.className = 'caret';
  caret.textContent = '▾';
  badge.appendChild(img);
  badge.appendChild(label);
  badge.appendChild(caret);
  const MODE_ITEMS = [
    ['auto', 'Auto MoE', '사이트별 자동 최적화 (기본)', '#38bdf8', null],
    ['pure', 'Pure', '순정 크롬 100% 호환', '#94a3b8', 'Pure'],
    ['media', 'Media', '4K·유튜브 프레임/버퍼 최적화', '#f43f5e', 'Media'],
    ['social', 'Social', '인스타·SNS 메모리 절감', '#a855f7', 'Social'],
    ['turbo', 'Turbo', '초고속 경량 로딩 (AI/텍스트)', '#22c55e', 'Turbo'],
  ];
  const modeMenu = document.createElement('div');
  modeMenu.className = 'mode-menu';
  modeMenu.setAttribute('role', 'menu');
  const modeHeader = document.createElement('div');
  modeHeader.className = 'mode-header';
  modeHeader.textContent = 'FEBECO 모드 선택';
  modeMenu.appendChild(modeHeader);
  const modeButtons = new Map();
  let selectedMode = 'auto';
  const closeMenu = () => {{
    modeMenu.classList.remove('open');
    badge.setAttribute('aria-expanded', 'false');
  }};
  for (const [id, name, desc, color, expertName] of MODE_ITEMS) {{
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'mode-item';
    btn.setAttribute('role', 'menuitemradio');
    const dot = document.createElement('span');
    dot.className = 'mode-dot';
    dot.style.background = color;
    dot.style.boxShadow = `0 0 8px ${{color}}`;
    const meta = document.createElement('span');
    meta.className = 'mode-meta';
    const nameEl = document.createElement('span');
    nameEl.className = 'mode-name';
    nameEl.textContent = name;
    const descEl = document.createElement('span');
    descEl.className = 'mode-desc';
    descEl.textContent = desc;
    meta.appendChild(nameEl);
    meta.appendChild(descEl);
    const chk = document.createElement('span');
    chk.className = 'mode-check';
    chk.textContent = '✓';
    btn.appendChild(dot);
    btn.appendChild(meta);
    btn.appendChild(chk);
    btn.addEventListener('click', (e) => {{
      e.stopPropagation();
      selectedMode = id;
      window.__FEBECO_MODE_REQ__ = id;
      window.__FEBECO_MODE_SEL__ = id;
      if (expertName) window.__FEBECO_EXPERT__ = expertName;
      if (document.documentElement) {{
        document.documentElement.setAttribute('data-febeco-mode-req', id);
        document.documentElement.setAttribute('data-febeco-mode-sel', id);
        if (expertName) document.documentElement.setAttribute('data-febeco-expert', expertName);
      }}
      closeMenu();
      render();
    }});
    modeMenu.appendChild(btn);
    modeButtons.set(id, btn);
  }}
  const sep = document.createElement('div');
  sep.className = 'mode-sep';
  modeMenu.appendChild(sep);
  const compactBtn = document.createElement('button');
  compactBtn.type = 'button';
  compactBtn.className = 'mode-util';
  compactBtn.addEventListener('click', (e) => {{
    e.stopPropagation();
    const c = badge.classList.toggle('compact');
    try {{ window.localStorage.setItem(KEY, c ? '1' : '0'); }} catch (_) {{}}
    closeMenu();
    render();
  }});
  modeMenu.appendChild(compactBtn);
  const ctrlBtn = document.createElement('button');
  ctrlBtn.type = 'button';
  ctrlBtn.className = 'ctrl-btn';
  badge.addEventListener('click', (e) => {{
    e.stopPropagation();
    const open = modeMenu.classList.toggle('open');
    badge.setAttribute('aria-expanded', open ? 'true' : 'false');
    if (open) render();
  }});
  document.addEventListener('click', (e) => {{
    if (!modeMenu.classList.contains('open')) return;
    if (e.composedPath && e.composedPath().includes(host)) return;
    closeMenu();
  }});
  document.addEventListener('keydown', (e) => {{
    if (e.key === 'Escape' && modeMenu.classList.contains('open')) closeMenu();
  }});
  ctrlBtn.addEventListener('click', (e) => {{
    e.stopPropagation();
    const root = document.documentElement;
    if (ctrlBtn.classList.contains('take')) {{
      if (root) root.setAttribute('data-febeco-control', 'user');
      window.__FEBECO_CONTROL__ = 'user';
      window.__FEBECO_COLLAB_STATUS__ = {{ mode: 'needs_human', label: '내 제어 중' }};
    }} else if (ctrlBtn.classList.contains('give')) {{
      if (root) root.setAttribute('data-febeco-control', 'ai');
      window.__FEBECO_CONTROL__ = 'ai';
      window.__FEBECO_COLLAB_STATUS__ = {{ mode: 'working', label: 'AI 제어 중' }};
    }}
    render();
  }});
  const fwBadge = document.createElement('span');
  fwBadge.className = 'fw-badge';
  fwBadge.setAttribute('role', 'status');
  bar.appendChild(badge);
  bar.appendChild(ctrlBtn);
  bar.appendChild(fwBadge);
  shadow.appendChild(style);
  shadow.appendChild(glowFrame);
  shadow.appendChild(bar);
  shadow.appendChild(modeMenu);
  const STATES = {{
    idle: ['febeco', ''],
    working: ['febeco · AI 제어 중', 'working'],
    needs_human: ['febeco · 내 제어 중', 'needs-human'],
  }};
  const EXPERTS = ['Pure', 'Media', 'Social', 'Turbo'];
  const FIREWALL = {{
    require_approval: ['⚠ 승인 필요', 'require-approval', 'Action Firewall: 사용자의 승인이 있어야 AI가 이 작업을 진행합니다'],
    blocked: ['⛔ 차단됨', 'blocked', 'Action Firewall: 위험한 작업이라 AI가 실행할 수 없습니다'],
  }};
  const renderFirewall = () => {{
    const fw = window.__FEBECO_FIREWALL__;
    const decision = fw && typeof fw === 'object' && typeof fw.decision === 'string' ? fw.decision : '';
    if (!Object.prototype.hasOwnProperty.call(FIREWALL, decision)) {{
      if (fwBadge.className !== 'fw-badge') fwBadge.className = 'fw-badge';
      if (fwBadge.textContent) fwBadge.textContent = '';
      return;
    }}
    const [text, cls, hint] = FIREWALL[decision];
    const summary = typeof fw.summary === 'string' ? fw.summary.slice(0, 200) : '';
    const title = summary ? `${{summary}}\n${{hint}}` : hint;
    if (fwBadge.className !== `fw-badge ${{cls}}`) fwBadge.className = `fw-badge ${{cls}}`;
    if (fwBadge.textContent !== text) fwBadge.textContent = text;
    if (fwBadge.title !== title) fwBadge.title = title;
  }};
  const render = () => {{
    const status = window.__FEBECO_COLLAB_STATUS__;
    const control = (document.documentElement && document.documentElement.getAttribute('data-febeco-control')) || window.__FEBECO_CONTROL__;
    let mode = status && Object.prototype.hasOwnProperty.call(STATES, status.mode) ? status.mode : 'idle';
    if (control === 'user') mode = 'needs_human';
    const [baseText, className] = STATES[mode];
    const expert = window.__FEBECO_EXPERT__;
    const text = mode === 'idle' && EXPERTS.includes(expert) ? `febeco - ${{expert}}` : baseText;
    const detail = mode === 'idle' ? '' : String((status && (status.reason || status.label)) || '').slice(0, 200);
    const title = detail ? `${{detail}}\n${{TITLE}}` : TITLE;
    if (label.textContent !== text) label.textContent = text;
    if (badge.title !== title) badge.title = title;
    badge.classList.toggle('working', className === 'working');
    badge.classList.toggle('needs-human', className === 'needs-human');
    glowFrame.classList.toggle('working', className === 'working');
    glowFrame.classList.toggle('needs-human', className === 'needs-human');
    if (mode === 'working') {{
      ctrlBtn.className = 'ctrl-btn take';
      ctrlBtn.textContent = '권한 얻기';
    }} else if (mode === 'needs_human') {{
      ctrlBtn.className = 'ctrl-btn give';
      ctrlBtn.textContent = 'AI에 권한 주기';
    }} else {{
      ctrlBtn.className = 'ctrl-btn';
      ctrlBtn.textContent = '';
    }}
    renderFirewall();
    const sel = window.__FEBECO_MODE_SEL__ || (document.documentElement && document.documentElement.getAttribute('data-febeco-mode-sel'));
    if (sel && modeButtons.has(sel)) selectedMode = sel;
    for (const [id, btn] of modeButtons.entries()) {{
      const active = id === selectedMode;
      btn.classList.toggle('active', active);
      btn.setAttribute('aria-checked', active ? 'true' : 'false');
    }}
    const cLabel = badge.classList.contains('compact') ? '배지 확장' : '배지 아이콘만 보기';
    if (compactBtn.textContent !== cLabel) compactBtn.textContent = cLabel;
  }};
  render();
  setInterval(render, 400);
  if (document.documentElement) document.documentElement.appendChild(host);
  return true;
}})()"#
    ))
}

#[cfg(windows)]
#[allow(clippy::upper_case_acronyms)]
mod win_brand {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    type HWND = *mut c_void;
    type HICON = *mut c_void;
    type HINSTANCE = *mut c_void;
    type BOOL = i32;
    type LPARAM = isize;
    type WPARAM = usize;
    type LRESULT = isize;
    type WndEnumProc = unsafe extern "system" fn(HWND, LPARAM) -> BOOL;

    const IMAGE_ICON: u32 = 1;
    const LR_LOADFROMFILE: u32 = 0x0000_0010;
    const WM_SETICON: u32 = 0x0080;
    const ICON_SMALL: WPARAM = 0;
    const ICON_BIG: WPARAM = 1;

    #[link(name = "user32")]
    extern "system" {
        fn LoadImageW(
            hinst: HINSTANCE,
            name: *const u16,
            img_type: u32,
            cx: i32,
            cy: i32,
            load_flags: u32,
        ) -> HICON;
        fn EnumWindows(enum_func: WndEnumProc, lparam: LPARAM) -> BOOL;
        fn GetWindowThreadProcessId(hwnd: HWND, process_id: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: HWND) -> BOOL;
        fn SendMessageW(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
    }

    struct EnumState {
        target_pid: u32,
        small_icon: HICON,
        big_icon: HICON,
        applied: usize,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam as *mut EnumState);
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == state.target_pid {
            if !state.small_icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_SMALL, state.small_icon as LPARAM);
            }
            if !state.big_icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_BIG, state.big_icon as LPARAM);
            }
            state.applied += 1;
        }
        1
    }

    /// Loads `ico_path` and applies it to visible top-level windows owned by `pid`
    /// so the Windows taskbar and title bar display the Febeco Aurora Orb icon.
    pub fn apply_taskbar_icon(pid: u32, ico_path: &Path) -> usize {
        let wide: Vec<u16> = ico_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let small_icon = LoadImageW(
                std::ptr::null_mut(),
                wide.as_ptr(),
                IMAGE_ICON,
                16,
                16,
                LR_LOADFROMFILE,
            );
            let big_icon = LoadImageW(
                std::ptr::null_mut(),
                wide.as_ptr(),
                IMAGE_ICON,
                48,
                48,
                LR_LOADFROMFILE,
            );
            if small_icon.is_null() && big_icon.is_null() {
                return 0;
            }
            let mut state = EnumState {
                target_pid: pid,
                small_icon,
                big_icon,
                applied: 0,
            };
            EnumWindows(enum_cb, (&mut state as *mut EnumState) as LPARAM);
            state.applied
        }
    }
}

#[cfg(not(windows))]
mod win_brand {
    use std::path::Path;
    pub fn apply_taskbar_icon(_pid: u32, _ico_path: &Path) -> usize {
        0
    }
}

/// Whether this install holds an active Pro subscription (see `settings.rs`).
fn pro_gpu_entitled() -> bool {
    settings::FebecoSettings::load().pro_active
}

#[tokio::main]
async fn main() {
    // Always write logs to stderr so stdout stays clean for JSON / MCP stdio.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();

    let cli = Cli::parse();
    if let Err(err) = run(cli).await {
        eprintln!("febeco error: {err}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> FebecoResult<()> {
    match cli.command {
        Commands::Start {
            port,
            profile,
            inherit,
            chrome,
            headless,
            block_bloat,
            media_boost,
            turbo,
            pro_accel,
            no_branding,
            pure,
            urls,
        } => {
            // Pro GPU is a subscriber feature: there is no separate launcher for it.
            // An active Pro entitlement turns it on automatically (except in Pure);
            // `--pro-accel` is accepted for compatibility but no longer decides it.
            let _ = pro_accel;
            let pro_accel = !pure && pro_gpu_entitled();
            let chosen_port = match port {
                Some(p) => p,
                None => {
                    let live_profile = profile.clone().unwrap_or_else(default_profile_dir);
                    let existing_port = live_browser_port(&live_profile).await;
                    if !headless && CdpEngine::connect(existing_port).await.is_ok() {
                        let start_url = if !no_branding {
                            find_branding_extension_dir()
                                .and_then(|d| path_to_file_url(&d.join("newtab.html")))
                        } else {
                            None
                        };
                        let prof = profile.clone().unwrap_or_else(default_profile_dir);
                        if let Ok(chrome_bin) =
                            febeco_launcher::find_chrome_binary(chrome.as_deref())
                        {
                            let mut cmd = std::process::Command::new(&chrome_bin);
                            cmd.arg(format!("--user-data-dir={}", prof.display()));
                            #[cfg(target_os = "linux")]
                            if !no_branding {
                                cmd.arg("--class=febeco-browser");
                            }
                            if !urls.is_empty() {
                                for u in &urls {
                                    cmd.arg(u);
                                }
                            } else {
                                cmd.arg("--new-window");
                                if let Some(ref u) = start_url {
                                    cmd.arg(u);
                                }
                            }
                            let _ = cmd.spawn();
                            let out = serde_json::json!({
                                "reused_existing": true,
                                "opened_visible_window": true,
                                "port": existing_port,
                                "chrome_path": chrome_bin,
                            });
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&out)
                                    .map_err(|e| FebecoError::Internal(e.to_string()))?
                            );
                            return Ok(());
                        }
                    }
                    pick_available_port(9222)?
                }
            };
            let hw = if media_boost || pro_accel {
                Some(probe_hardware())
            } else {
                None
            };
            let plugin_info = hw
                .as_ref()
                .map(|h| resolve_accel(pro_accel, &febeco_data_dir().join("plugins"), h));

            let mut extra_args = Vec::new();
            #[cfg(target_os = "linux")]
            if !headless && !no_branding {
                extra_args.push("--class=febeco-browser".to_string());
            }
            let branding_ext = if !headless && !no_branding {
                find_branding_extension_dir()
            } else {
                None
            };
            let mut branding_start_url: Option<String> = None;
            if let Some(ref ext_dir) = branding_ext {
                extra_args.push(format!("--load-extension={}", ext_dir.display()));
                if urls.is_empty() {
                    if let Some(url) = path_to_file_url(&ext_dir.join("newtab.html")) {
                        branding_start_url = Some(url.clone());
                        extra_args.push(url);
                    }
                }
            }
            if !urls.is_empty() {
                extra_args.extend(urls);
            }
            let branding_icon = if !headless && !no_branding {
                find_branding_icon_path()
            } else {
                None
            };

            let cfg = LaunchConfig {
                chrome_path: chrome,
                profile_dir: profile.unwrap_or_else(default_profile_dir),
                port: chosen_port,
                inherit_profile: inherit,
                block_bloat,
                headless,
                turbo,
                media_boost,
                pro_accel,
                gpu_tier: hw.as_ref().map(|h| h.tier),
                extra_args,
            };
            let mut browser = launch(cfg).await?;
            write_active_port(chosen_port);

            if let Some(icon_path) = branding_icon.clone() {
                let pid = browser.info.pid;
                tokio::spawn(async move {
                    let mut applied_once = false;
                    for _ in 0..20 {
                        let count = win_brand::apply_taskbar_icon(pid, &icon_path);
                        if count > 0 {
                            if applied_once {
                                break;
                            }
                            applied_once = true;
                            tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                        } else {
                            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                        }
                    }
                });
            }

            let badge_js = branding_ext.as_deref().and_then(build_badge_injection_js);
            let settings_url = branding_ext
                .as_deref()
                .and_then(|d| path_to_file_url(&d.join("settings.html")));
            let router_mode = if pure {
                RouterMode::PureLocked
            } else {
                RouterMode::AutoMoe
            };
            let update_state =
                std::sync::Arc::new(std::sync::Mutex::new(updater::UpdateStatus::idle()));
            let initial_settings = settings::FebecoSettings::load();
            let settings_view =
                std::sync::Arc::new(std::sync::Mutex::new(initial_settings.public_view(None)));
            let restart_notify = std::sync::Arc::new(tokio::sync::Notify::new());
            if !headless && initial_settings.telemetry_opt_in {
                let s_tel = initial_settings.clone();
                let mode_str = if pro_accel {
                    "pro_gpu"
                } else if pure {
                    "pure"
                } else {
                    "auto_moe"
                };
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                    let _ =
                        settings::send_opt_in_telemetry(&s_tel, mode_str, serde_json::json!({}))
                            .await;
                });
            }
            if !headless {
                let st_bg = std::sync::Arc::clone(&update_state);
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                    loop {
                        let _ =
                            updater::check_and_stage_update(std::sync::Arc::clone(&st_bg), true)
                                .await;
                        tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
                    }
                });
            }
            {
                let cdp_port = chosen_port;
                let st_loop = std::sync::Arc::clone(&update_state);
                let set_loop = std::sync::Arc::clone(&settings_view);
                let notify_loop = std::sync::Arc::clone(&restart_notify);
                let relaunch_base = updater::RelaunchPlan {
                    daemon_pid: std::process::id(),
                    port: chosen_port,
                    pro_accel,
                    pure,
                    urls: Vec::new(),
                };
                tokio::spawn(async move {
                    if let Ok(engine) = CdpEngine::connect(cdp_port).await {
                        run_background_loop(
                            engine,
                            badge_js,
                            settings_url,
                            router_mode,
                            st_loop,
                            set_loop,
                            notify_loop,
                            relaunch_base,
                        )
                        .await;
                    }
                });
            }

            let out = serde_json::json!({
                "launch": browser.info,
                "toggles": {
                    "block_bloat": block_bloat,
                    "media_boost": media_boost,
                    "turbo": turbo,
                    "pro_accel": pro_accel,
                },
                "router_mode": router_mode,
                "branding": {
                    "enabled": !headless && !no_branding,
                    "extension_dir": branding_ext,
                    "start_page": branding_start_url,
                    "taskbar_icon": branding_icon,
                },
                "hardware": hw,
                "accel_plugin": plugin_info,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&out)
                    .map_err(|e| FebecoError::Internal(e.to_string()))?
            );
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    let _ = std::fs::remove_file(active_port_file());
                    browser.shutdown().await?;
                }
                _ = restart_notify.notified() => {
                    let _ = std::fs::remove_file(active_port_file());
                    browser.shutdown().await?;
                }
                _ = browser.wait() => {
                    let _ = std::fs::remove_file(active_port_file());
                }
            }
            Ok(())
        }
        Commands::Mcp {
            port,
            auto_launch,
            profile,
            inherit,
            chrome,
            headless,
            block_bloat,
            media_boost,
            turbo,
            pro_accel,
            no_tracker_block,
            vault_path,
        } => {
            // Open the vault first: a corrupt file must fail before a browser is launched.
            let vault_path = local_cli::vault_path_from_env(vault_path);
            let vault = local_cli::open_vault(&vault_path)?;
            let pro_accel = pro_accel && pro_gpu_entitled();
            tracing::info!(path = %vault_path.display(), "context vault opened");
            let profile_dir = profile.unwrap_or_else(default_profile_dir);
            let target_port = match port {
                Some(p) => p,
                None => live_browser_port(&profile_dir).await,
            };
            let hw = if media_boost || pro_accel {
                Some(probe_hardware())
            } else {
                None
            };
            if let Some(ref h) = hw {
                let _ = resolve_accel(pro_accel, &febeco_data_dir().join("plugins"), h);
            }
            let mut owned_browser: Option<RunningBrowser> = None;
            let engine = match CdpEngine::connect(target_port).await {
                Ok(eng) => eng,
                Err(_) if auto_launch => {
                    // Never start a second browser on a profile that is in use:
                    // Chromium would only open another window in it.
                    if let Some((pid, _)) = running_profile_browser(&profile_dir) {
                        if process_alive(pid) {
                            return Err(FebecoError::LaunchFailed(format!(
                                "the Febeco profile is already open (pid {pid}) without a reachable DevTools port; not opening another window"
                            )));
                        }
                    }
                    let launch_port = match port {
                        Some(p) => p,
                        None => pick_available_port(9222)?,
                    };
                    let cfg = LaunchConfig {
                        chrome_path: chrome,
                        profile_dir: profile_dir.clone(),
                        port: launch_port,
                        inherit_profile: inherit,
                        block_bloat,
                        headless,
                        turbo,
                        media_boost,
                        pro_accel,
                        gpu_tier: hw.as_ref().map(|h| h.tier),
                        extra_args: Vec::new(),
                    };
                    owned_browser = Some(launch(cfg).await?);
                    write_active_port(launch_port);
                    CdpEngine::connect(launch_port).await?
                }
                Err(e) => return Err(e),
            };

            if media_boost {
                let _ = engine.set_media_boost(true).await;
            }
            if turbo {
                let _ = engine.set_load_mode(LoadMode::Turbo).await;
            } else if !no_tracker_block && block_bloat {
                let _ = engine.set_tracker_blocking(true).await;
            } else if no_tracker_block {
                let _ = engine.set_tracker_blocking(false).await;
            }

            let server = McpServer::new(Arc::new(engine)).with_vault(vault);
            let res = server.run_stdio().await;
            if let Some(mut b) = owned_browser {
                let _ = std::fs::remove_file(active_port_file());
                let _ = b.shutdown().await;
            }
            res
        }
        Commands::Hw {
            pro_accel,
            plugin_dir,
        } => {
            let hw = probe_hardware();
            let dir = plugin_dir.unwrap_or_else(|| febeco_data_dir().join("plugins"));
            let plugin = resolve_accel(pro_accel, &dir, &hw);
            let snapshot = memory_guard::sample_browser_memory();
            let policy = memory_guard::MemoryGuardPolicy::default();
            let memory_guard =
                local_cli::hw_memory_guard_json(std::env::consts::OS, snapshot, &policy);
            let tuning = local_cli::hw_tuning();
            let out = serde_json::json!({
                "hardware": hw,
                "accel_plugin": plugin,
                "memory_guard": memory_guard,
                "tuning": tuning,
            });
            print_json(&out)
        }
        Commands::ProBench {
            plugin_dir,
            url,
            iters,
            out,
        } => {
            let hw = probe_hardware();
            let dir = plugin_dir.unwrap_or_else(|| febeco_data_dir().join("plugins"));
            let plugin = resolve_accel(true, &dir, &hw);
            let flags = AccelProfileFlags {
                tf32: true,
                fp8: matches!(
                    hw.tier,
                    febeco_contracts::GpuTier::NvidiaAdaFp8
                        | febeco_contracts::GpuTier::NvidiaBlackwellFp4
                ),
                nvfp4: matches!(hw.tier, febeco_contracts::GpuTier::NvidiaBlackwellFp4),
                cuda_graph: true,
                direct_io: true,
                pinned_io: true,
            };
            let frame = GpuFrameHandle {
                shared_handle: 0,
                width: 1920,
                height: 1080,
                dxgi_format: 87,
                capture_ms: 0.0,
            };
            let mut sum_total = 0.0;
            let mut sum_infer = 0.0;
            let mut last_res = None;
            let mut last_suggestion = None;
            for _ in 0..iters.max(1) {
                let url_clone = url.clone();
                let (res, suggestion) = run_overlapped(true, &dir, frame, flags, move || {
                    evaluate_proactive(&ScreenContext {
                        url: url_clone,
                        title: "Inbox (3 unread)".to_string(),
                        scene_hint: None,
                        unread_hint: Some(3),
                        has_video: false,
                        has_form: false,
                    })
                });
                sum_total += res.timings.total_ms;
                sum_infer += res.timings.infer_ms;
                last_res = Some(res);
                last_suggestion = suggestion;
            }
            let n = iters.max(1) as f64;
            let report = serde_json::json!({
                "hardware": hw,
                "accel_plugin": plugin,
                "iters": iters.max(1),
                "avg_total_ms": (sum_total / n * 1000.0).round() / 1000.0,
                "avg_infer_ms": (sum_infer / n * 1000.0).round() / 1000.0,
                "last_timings": last_res.as_ref().map(|r| r.timings),
                "last_scene": last_res.as_ref().map(|r| &r.scene),
                "used_plugin": last_res.as_ref().map(|r| r.used_plugin).unwrap_or(false),
                "proactive_suggestion": last_suggestion,
            });
            let json = serde_json::to_string_pretty(&report)
                .map_err(|e| FebecoError::Internal(e.to_string()))?;
            if let Some(path) = out {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&path, &json).await?;
            }
            println!("{json}");
            Ok(())
        }
        Commands::BenchCapture {
            iters,
            plugin_dir,
            out,
        } => {
            let dir = plugin_dir.unwrap_or_else(|| febeco_data_dir().join("plugins"));
            let report = bench_capture::run(&dir, iters.max(1))?;
            let json = serde_json::to_string_pretty(&report)
                .map_err(|e| FebecoError::Internal(e.to_string()))?;
            if let Some(path) = out {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&path, &json).await?;
            }
            println!("{json}");
            Ok(())
        }
        Commands::BenchMedia {
            urls,
            runs,
            chrome,
            headless,
            out,
        } => {
            let url_list: Vec<String> = urls
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let hw = probe_hardware();
            let vanilla = bench_media_mode(
                "vanilla",
                9335,
                false,
                None,
                &url_list,
                runs.max(1),
                chrome.clone(),
                headless,
            )
            .await?;
            let boosted = bench_media_mode(
                "febeco_media_boost",
                9336,
                true,
                Some(hw.tier),
                &url_list,
                runs.max(1),
                chrome,
                headless,
            )
            .await?;
            let speedup_pct = if vanilla.avg_total_nav_ms > 0.0 {
                ((vanilla.avg_total_nav_ms - boosted.avg_total_nav_ms) / vanilla.avg_total_nav_ms)
                    * 100.0
            } else {
                0.0
            };
            let report = serde_json::json!({
                "hardware": hw,
                "runs": runs.max(1),
                "urls": url_list,
                "vanilla_chrome": vanilla,
                "febeco_media_boost": boosted,
                "media_boost_speedup_pct": speedup_pct,
            });
            let json = serde_json::to_string_pretty(&report)
                .map_err(|e| FebecoError::Internal(e.to_string()))?;
            if let Some(path) = out {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&path, &json).await?;
            }
            println!("{json}");
            Ok(())
        }
        Commands::BenchMemory { out } => {
            let stats = tokio::task::spawn_blocking(memory_guard::trim_browser_memory)
                .await
                .map_err(|e| FebecoError::Internal(e.to_string()))?;
            let json = serde_json::to_string_pretty(&stats)
                .map_err(|e| FebecoError::Internal(e.to_string()))?;
            if let Some(path) = out {
                std::fs::write(&path, &json)
                    .map_err(|e| FebecoError::Internal(format!("write {}: {e}", path.display())))?;
            }
            println!("{json}");
            Ok(())
        }
        Commands::MemoryGuard {
            port,
            threshold_mb,
            force,
            trim_only,
        } => {
            let policy = memory_guard::MemoryGuardPolicy {
                idle_discard_threshold_mb: threshold_mb,
                min_idle_tabs: memory_guard::DEFAULT_MIN_IDLE_TABS,
            };
            let snapshot_before = tokio::task::spawn_blocking(memory_guard::sample_browser_memory)
                .await
                .map_err(|e| FebecoError::Internal(e.to_string()))?;
            let trim_stats = tokio::task::spawn_blocking(memory_guard::trim_browser_memory)
                .await
                .map_err(|e| FebecoError::Internal(e.to_string()))?;

            let mut should_discard = false;
            let mut discard_report = None;

            if !trim_only {
                if let Some(cdp_port) = port {
                    let engine = CdpEngine::connect(cdp_port).await?;
                    let tabs = engine.list_tabs().await?;
                    let keep_tabs: Vec<String> = tabs
                        .iter()
                        .filter(|t| t.active || t.is_agent_tab)
                        .map(|t| t.id.clone())
                        .collect();
                    let idle_tabs = tabs.len().saturating_sub(keep_tabs.len());
                    let rss_mb = if trim_stats.processes_trimmed > 0 {
                        trim_stats.after_mb
                    } else {
                        snapshot_before.total_rss_mb
                    };
                    should_discard =
                        force || memory_guard::should_discard_idle_tabs(rss_mb, idle_tabs, &policy);
                    if should_discard {
                        discard_report = Some(engine.discard_inactive_tabs(&keep_tabs).await?);
                    }
                }
            }

            let snapshot_after = tokio::task::spawn_blocking(memory_guard::sample_browser_memory)
                .await
                .map_err(|e| FebecoError::Internal(e.to_string()))?;
            let report = local_cli::build_memory_guard_report(
                std::env::consts::OS,
                snapshot_before,
                policy,
                should_discard,
                trim_stats,
                discard_report,
                snapshot_after,
            );
            let out =
                serde_json::to_value(&report).map_err(|e| FebecoError::Internal(e.to_string()))?;
            print_json(&out)
        }
        Commands::BenchPool {
            pool_size,
            base_port,
            headless,
            pro_accel,
            dry_run,
            urls,
        } => {
            let recommended = local_cli::default_pool_size();
            let size = pool_size.unwrap_or(recommended);
            let url_list = local_cli::parse_pool_urls(&urls);
            let hw = if pro_accel {
                Some(probe_hardware())
            } else {
                None
            };
            let base_profile_dir =
                std::env::temp_dir().join(format!("febeco-bench-pool-{}", std::process::id()));
            let cfg = WarmPoolConfig {
                size,
                base_port,
                base_profile_dir: base_profile_dir.clone(),
                base_launch: LaunchConfig {
                    headless,
                    pro_accel,
                    gpu_tier: hw.as_ref().map(|h| h.tier),
                    ..LaunchConfig::default()
                },
            };
            let plans = local_cli::validate_pool_plan(&cfg)?;
            let pool_config_summary = local_cli::WarmPoolConfigSummary::from(&cfg);
            let slot_summaries: Vec<local_cli::PoolSlotPlanSummary> = plans
                .iter()
                .map(local_cli::PoolSlotPlanSummary::from)
                .collect();

            if dry_run {
                let out = serde_json::json!({
                    "dry_run": true,
                    "recommended_pool_size": recommended,
                    "pool_config": pool_config_summary,
                    "slots": slot_summaries,
                    "urls": url_list,
                });
                return print_json(&out);
            }

            let _ = std::fs::remove_dir_all(&base_profile_dir);
            let rss_before = tokio::task::spawn_blocking(memory_guard::sample_browser_memory)
                .await
                .map_err(|e| FebecoError::Internal(e.to_string()))?;
            let launch_start = Instant::now();
            let mut pool = WarmChromePool::launch(cfg).await?;
            let launch_ms = launch_start.elapsed().as_millis() as u64;

            let dispatch_res = run_bench_pool_dispatch(&pool, &url_list).await;
            let rss_peak = tokio::task::spawn_blocking(memory_guard::sample_browser_memory)
                .await
                .map_err(|e| FebecoError::Internal(e.to_string()))?;
            let shutdown_res = pool.shutdown_all().await;
            let _ = std::fs::remove_dir_all(&base_profile_dir);
            let rss_after = tokio::task::spawn_blocking(memory_guard::sample_browser_memory)
                .await
                .map_err(|e| FebecoError::Internal(e.to_string()))?;

            let (wall_ms, pages, slot_stats) = dispatch_res?;
            shutdown_res?;

            let out = serde_json::json!({
                "dry_run": false,
                "recommended_pool_size": recommended,
                "pool_config": pool_config_summary,
                "slots": slot_summaries,
                "urls": url_list,
                "launch_ms": launch_ms,
                "wall_ms": wall_ms,
                "rss_before": rss_before,
                "rss_peak": rss_peak,
                "rss_after": rss_after,
                "slot_stats": slot_stats,
                "pages": pages,
            });
            print_json(&out)
        }
        Commands::SafetyCheck {
            url,
            action,
            label,
            text,
            field_type,
        } => {
            let out = local_cli::safety_check(
                &febeco_safety::ActionFirewall::default(),
                local_cli::SafetyCheckArgs {
                    url,
                    action,
                    label,
                    text,
                    field_type,
                },
            );
            print_json(&out)
        }
        Commands::VaultStatus { vault_path } => {
            let path = local_cli::vault_path_from_env(vault_path);
            print_json(&local_cli::vault_status(&path)?)
        }
        Commands::Status { port } => {
            let target_port = port.unwrap_or_else(read_active_port);
            let engine = CdpEngine::connect(target_port).await?;
            let tabs = engine.list_tabs().await?;
            let stats = engine.block_stats().await?;
            let out = serde_json::json!({
                "ok": true,
                "port": target_port,
                "tab_count": tabs.len(),
                "tabs": tabs,
                "tracker_blocking": stats,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&out)
                    .map_err(|e| FebecoError::Internal(e.to_string()))?
            );
            Ok(())
        }
        Commands::Bench {
            urls,
            runs,
            chrome,
            headless,
            out,
        } => {
            let url_list: Vec<String> = urls
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let report = run_benchmark(&url_list, runs.max(1), chrome, headless).await?;
            let json = serde_json::to_string_pretty(&report)
                .map_err(|e| FebecoError::Internal(e.to_string()))?;
            if let Some(path) = out {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&path, &json).await?;
            }
            println!("{json}");
            Ok(())
        }
        Commands::Update { check, apply } => {
            let state = std::sync::Arc::new(std::sync::Mutex::new(updater::UpdateStatus::idle()));
            let download = apply || !check;
            let status = updater::check_and_stage_update(state, download).await;
            println!(
                "{}",
                serde_json::to_string_pretty(&status)
                    .map_err(|e| FebecoError::Internal(e.to_string()))?
            );
            if apply && status.state == updater::UpdatePhase::Ready {
                if let Some(artifact) = &status.artifact {
                    let plan = updater::RelaunchPlan {
                        daemon_pid: std::process::id(),
                        port: read_active_port(),
                        pro_accel: false,
                        pure: false,
                        urls: Vec::new(),
                    };
                    updater::spawn_apply_and_restart(Path::new(artifact), &plan)
                        .map_err(FebecoError::Internal)?;
                }
            }
            Ok(())
        }
        Commands::Settings { telemetry_opt_in } => {
            let mut st = settings::FebecoSettings::load();
            if let Some(enabled) = telemetry_opt_in {
                st.telemetry_opt_in = enabled;
                st.save().map_err(FebecoError::Internal)?;
            }
            let view = st.public_view(None);
            println!(
                "{}",
                serde_json::to_string_pretty(&view)
                    .map_err(|e| FebecoError::Internal(e.to_string()))?
            );
            Ok(())
        }
        Commands::Pro { activate, clear } => {
            let mut st = settings::FebecoSettings::load();
            let view = if clear {
                st.pro_license_key = None;
                st.pro_active = false;
                st.pro_plan = None;
                st.pro_expires_at = None;
                st.save().map_err(FebecoError::Internal)?;
                st.public_view(Some("Pro 라이선스가 해제되었습니다".to_owned()))
            } else if let Some(key) = activate {
                settings::activate_and_sync_pro(&mut st, &key)
                    .await
                    .map_err(FebecoError::Internal)?
            } else {
                st.public_view(None)
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&view)
                    .map_err(|e| FebecoError::Internal(e.to_string()))?
            );
            Ok(())
        }
        Commands::TelemetrySend { mode } => {
            let st = settings::FebecoSettings::load();
            let sent = settings::send_opt_in_telemetry(&st, &mode, serde_json::json!({}))
                .await
                .map_err(FebecoError::Internal)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "telemetry_opt_in": st.telemetry_opt_in,
                    "sent": sent,
                }))
                .map_err(|e| FebecoError::Internal(e.to_string()))?
            );
            Ok(())
        }
    }
}

#[derive(Debug, Serialize)]
struct PageTiming {
    url: String,
    nav_ms: u64,
    dom_content_loaded_ms: Option<f64>,
    load_event_ms: Option<f64>,
}

#[derive(Debug, Serialize)]
struct ModeBench {
    mode: String,
    avg_startup_ms: f64,
    avg_total_nav_ms: f64,
    agent_workflow_ms: u64,
    blocked_requests: u64,
    pages: Vec<PageTiming>,
}

#[derive(Debug, Serialize)]
struct BenchReport {
    runs: usize,
    urls: Vec<String>,
    vanilla_chrome: ModeBench,
    febeco_v010: ModeBench,
    febeco_turbo_serial: ModeBench,
    febeco_turbo_parallel: ModeBench,
    turbo_serial_speedup_pct: f64,
    turbo_parallel_speedup_pct: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ManualModeRequest {
    AutoMoe,
    Pin(febeco_contracts::ExpertKind),
}

fn parse_mode_request(raw: &str) -> Option<ManualModeRequest> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" | "auto_moe" => Some(ManualModeRequest::AutoMoe),
        "pure" => Some(ManualModeRequest::Pin(febeco_contracts::ExpertKind::Pure)),
        "media" => Some(ManualModeRequest::Pin(febeco_contracts::ExpertKind::Media)),
        "social" => Some(ManualModeRequest::Pin(febeco_contracts::ExpertKind::Social)),
        "turbo" | "agent_turbo" => Some(ManualModeRequest::Pin(
            febeco_contracts::ExpertKind::AgentTurbo,
        )),
        _ => None,
    }
}

fn mode_selection_token(expert: febeco_contracts::ExpertKind) -> &'static str {
    match expert {
        febeco_contracts::ExpertKind::Pure => "pure",
        febeco_contracts::ExpertKind::Media => "media",
        febeco_contracts::ExpertKind::Social => "social",
        febeco_contracts::ExpertKind::AgentTurbo => "turbo",
    }
}

const POLL_MODE_REQ_JS: &str = r#"(() => {
  const r = window.__FEBECO_MODE_REQ__;
  if (!r) return '';
  window.__FEBECO_MODE_REQ__ = null;
  if (document.documentElement) document.documentElement.removeAttribute('data-febeco-mode-req');
  return typeof r === 'string' ? r : (r.mode || '');
})()"#;

fn mode_selection_js(token: &str) -> String {
    format!(
        "window.__FEBECO_MODE_SEL__ = '{token}'; if (document.documentElement) document.documentElement.setAttribute('data-febeco-mode-sel', '{token}');"
    )
}

const POLL_UPDATE_REQ_JS: &str = r#"(() => {
  const r = window.__FEBECO_UPDATE_REQ__;
  if (!r) return '';
  window.__FEBECO_UPDATE_REQ__ = null;
  if (document.documentElement) document.documentElement.removeAttribute('data-febeco-update-req');
  return typeof r === 'string' ? r : '';
})()"#;

const POLL_SETTINGS_REQ_JS: &str = r#"(() => {
  const r = window.__FEBECO_SETTINGS_REQ__;
  if (!r) return '';
  window.__FEBECO_SETTINGS_REQ__ = null;
  if (document.documentElement) document.documentElement.removeAttribute('data-febeco-settings-req');
  return typeof r === 'string' ? r : '';
})()"#;

fn is_chromium_help_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let base = lower.split(['?', '#']).next().unwrap_or("");
    let trimmed = base.trim_end_matches('/');
    matches!(
        trimmed,
        "chrome://settings/help" | "chrome://help" | "chrome://chrome"
    )
}

fn is_febeco_settings_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let base = lower.split(['?', '#']).next().unwrap_or("");
    (base.starts_with("file://") || base.starts_with("chrome-extension://"))
        && base.ends_with("/settings.html")
}

/// Background CDP loop: stamps the minimal mode-picker badge on web tabs,
/// links `chrome://settings/help` to Febeco's unified Settings & About/Update page,
/// handles update/settings requests on `settings.html`, and (in Auto MoE) trims
/// browser memory and discards idle tabs every 60 s.
#[allow(clippy::too_many_arguments)]
async fn run_background_loop(
    engine: CdpEngine,
    badge_js: Option<String>,
    settings_url: Option<String>,
    mode: RouterMode,
    update_state: std::sync::Arc<std::sync::Mutex<updater::UpdateStatus>>,
    settings_view: std::sync::Arc<std::sync::Mutex<settings::PublicSettingsView>>,
    restart_notify: std::sync::Arc<tokio::sync::Notify>,
    relaunch_base: updater::RelaunchPlan,
) {
    const TICK_MS: u64 = 800;
    const GUARD_EVERY: u32 = 75; // 75 ticks * 0.8 s = 60 s
    let mut router = MoeRouter::new(mode);
    let mut active_mode = mode;
    if mode == RouterMode::PureLocked {
        let _ = engine.set_router_mode(mode).await;
    }
    let mut badged: HashMap<String, String> = HashMap::new();
    let mut routed: HashMap<String, String> = HashMap::new();
    let mut manual_override: HashMap<String, febeco_contracts::ExpertKind> = HashMap::new();
    let mut upd_stamped: HashMap<String, String> = HashMap::new();
    let mut set_stamped: HashMap<String, String> = HashMap::new();
    let mut ticks: u32 = 0;
    loop {
        if let Ok(tabs) = engine.list_tabs().await {
            let live: Vec<&str> = tabs.iter().map(|t| t.id.as_str()).collect();
            badged.retain(|id, _| live.contains(&id.as_str()));
            routed.retain(|id, _| live.contains(&id.as_str()));
            manual_override.retain(|id, _| live.contains(&id.as_str()));
            upd_stamped.retain(|id, _| live.contains(&id.as_str()));
            set_stamped.retain(|id, _| live.contains(&id.as_str()));

            let current_upd = update_state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let upd_js = current_upd.to_window_js();
            let upd_sig = serde_json::to_string(&current_upd).unwrap_or_default();

            let current_set = settings_view
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let set_js = current_set.to_window_js();
            let set_sig = serde_json::to_string(&current_set).unwrap_or_default();

            for tab in &tabs {
                // Redirect Chromium's Settings -> About (chrome://settings/help) into
                // Febeco's unified Settings & About/Update page and kick off an update check.
                if is_chromium_help_url(&tab.url) {
                    if let Some(ref target) = settings_url {
                        let st_clone = std::sync::Arc::clone(&update_state);
                        tokio::spawn(async move {
                            let _ = updater::check_and_stage_update(st_clone, true).await;
                        });
                        if engine.new_tab(Some(target), false).await.is_ok() {
                            let _ = engine.close_tab(&tab.id).await;
                        }
                    }
                    continue;
                }

                // Febeco Settings & About page: sync update status, privacy opt-in & Pro state.
                if is_febeco_settings_url(&tab.url) {
                    let tab_upd_key = format!("{}|{}", tab.url, upd_sig);
                    if upd_stamped.get(&tab.id) != Some(&tab_upd_key)
                        && engine.run_script(&tab.id, &upd_js).await.is_ok()
                    {
                        upd_stamped.insert(tab.id.clone(), tab_upd_key);
                    }
                    let tab_set_key = format!("{}|{}", tab.url, set_sig);
                    if set_stamped.get(&tab.id) != Some(&tab_set_key)
                        && engine.run_script(&tab.id, &set_js).await.is_ok()
                    {
                        set_stamped.insert(tab.id.clone(), tab_set_key);
                    }
                    if let Ok(val) = engine.run_script(&tab.id, POLL_SETTINGS_REQ_JS).await {
                        if let Some(req) = val
                            .value
                            .as_str()
                            .and_then(settings::parse_settings_request)
                        {
                            match req {
                                settings::SettingsRequest::SetTelemetry(enabled) => {
                                    let mut s = settings::FebecoSettings::load();
                                    s.telemetry_opt_in = enabled;
                                    let _ = s.save();
                                    let msg = if enabled {
                                        "익명 성능 개선 참여가 켜졌습니다"
                                    } else {
                                        "익명 성능 개선 참여가 꺼졌습니다"
                                    };
                                    *settings_view.lock().unwrap_or_else(|e| e.into_inner()) =
                                        s.public_view(Some(msg.to_owned()));
                                }
                                settings::SettingsRequest::ActivatePro(key) => {
                                    let sv = std::sync::Arc::clone(&settings_view);
                                    tokio::spawn(async move {
                                        let mut s = settings::FebecoSettings::load();
                                        let next =
                                            match settings::activate_and_sync_pro(&mut s, &key)
                                                .await
                                            {
                                                Ok(v) => v,
                                                Err(e) => s.public_view(Some(e)),
                                            };
                                        *sv.lock().unwrap_or_else(|e| e.into_inner()) = next;
                                    });
                                }
                                settings::SettingsRequest::ClearPro => {
                                    let mut s = settings::FebecoSettings::load();
                                    s.pro_license_key = None;
                                    s.pro_active = false;
                                    s.pro_plan = None;
                                    s.pro_expires_at = None;
                                    let _ = s.save();
                                    *settings_view.lock().unwrap_or_else(|e| e.into_inner()) = s
                                        .public_view(Some(
                                            "Pro 라이선스가 해제되었습니다".to_owned(),
                                        ));
                                }
                            }
                        }
                    }
                    if let Ok(val) = engine.run_script(&tab.id, POLL_UPDATE_REQ_JS).await {
                        if let Some(req) =
                            val.value.as_str().and_then(updater::parse_update_request)
                        {
                            match req {
                                updater::UpdateRequest::Check => {
                                    let st_clone = std::sync::Arc::clone(&update_state);
                                    tokio::spawn(async move {
                                        let _ =
                                            updater::check_and_stage_update(st_clone, true).await;
                                    });
                                }
                                updater::UpdateRequest::Restart => {
                                    let artifact_opt = {
                                        let mut st =
                                            update_state.lock().unwrap_or_else(|e| e.into_inner());
                                        if st.state == updater::UpdatePhase::Ready {
                                            let art = st.artifact.clone();
                                            st.state = updater::UpdatePhase::Applying;
                                            st.message = Some("업데이트 적용 중...".to_owned());
                                            art
                                        } else {
                                            None
                                        }
                                    };
                                    if let Some(artifact) = artifact_opt {
                                        let apply_js = update_state
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .to_window_js();
                                        let _ = engine.run_script(&tab.id, &apply_js).await;
                                        let mut plan = relaunch_base.clone();
                                        plan.urls = tabs
                                            .iter()
                                            .filter(|t| {
                                                t.url.starts_with("http://")
                                                    || t.url.starts_with("https://")
                                            })
                                            .map(|t| t.url.clone())
                                            .collect();
                                        if updater::spawn_apply_and_restart(
                                            Path::new(&artifact),
                                            &plan,
                                        )
                                        .is_ok()
                                        {
                                            restart_notify.notify_one();
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    continue;
                }

                if !(tab.url.starts_with("http://") || tab.url.starts_with("https://")) {
                    continue;
                }
                if routed.get(&tab.id) != Some(&tab.url) {
                    let (expert, sel_token) = if let Some(&pinned) = manual_override.get(&tab.id) {
                        (pinned, mode_selection_token(pinned))
                    } else {
                        let decision = router.route(&tab.url, tab.is_agent_tab);
                        let tok = if active_mode == RouterMode::PureLocked {
                            "pure"
                        } else {
                            "auto"
                        };
                        (decision.expert, tok)
                    };
                    let _ = engine.apply_tab_expert(&tab.id, expert).await;
                    let _ = engine
                        .run_script(&tab.id, &mode_selection_js(sel_token))
                        .await;
                    routed.insert(tab.id.clone(), tab.url.clone());
                }
                if let Some(js) = &badge_js {
                    if badged.get(&tab.id) != Some(&tab.url)
                        && engine.run_script(&tab.id, js).await.is_ok()
                    {
                        badged.insert(tab.id.clone(), tab.url.clone());
                    }
                }
                // Only surface the unobtrusive top-right "↻ 업데이트 재시작" pill on web tabs
                // once a newer verified release is actually ready to apply.
                if matches!(
                    current_upd.state,
                    updater::UpdatePhase::Ready | updater::UpdatePhase::Applying
                ) {
                    let tab_upd_key = format!("{}|{}", tab.url, upd_sig);
                    if upd_stamped.get(&tab.id) != Some(&tab_upd_key)
                        && engine.run_script(&tab.id, &upd_js).await.is_ok()
                    {
                        upd_stamped.insert(tab.id.clone(), tab_upd_key);
                    }
                    if current_upd.state == updater::UpdatePhase::Ready {
                        if let Ok(val) = engine.run_script(&tab.id, POLL_UPDATE_REQ_JS).await {
                            if val.value.as_str().and_then(updater::parse_update_request)
                                == Some(updater::UpdateRequest::Restart)
                            {
                                let artifact_opt = {
                                    let mut st =
                                        update_state.lock().unwrap_or_else(|e| e.into_inner());
                                    if st.state == updater::UpdatePhase::Ready {
                                        let art = st.artifact.clone();
                                        st.state = updater::UpdatePhase::Applying;
                                        st.message = Some("업데이트 적용 중...".to_owned());
                                        art
                                    } else {
                                        None
                                    }
                                };
                                if let Some(artifact) = artifact_opt {
                                    let apply_js = update_state
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .to_window_js();
                                    let _ = engine.run_script(&tab.id, &apply_js).await;
                                    let mut plan = relaunch_base.clone();
                                    plan.urls = tabs
                                        .iter()
                                        .filter(|t| {
                                            t.url.starts_with("http://")
                                                || t.url.starts_with("https://")
                                        })
                                        .map(|t| t.url.clone())
                                        .collect();
                                    if updater::spawn_apply_and_restart(Path::new(&artifact), &plan)
                                        .is_ok()
                                    {
                                        restart_notify.notify_one();
                                        return;
                                    }
                                }
                            }
                        }
                    }
                }
                if let Ok(val) = engine.run_script(&tab.id, POLL_MODE_REQ_JS).await {
                    if let Some(req) = val.value.as_str().and_then(parse_mode_request) {
                        match req {
                            ManualModeRequest::AutoMoe => {
                                if active_mode == RouterMode::PureLocked {
                                    let _ = engine.set_router_mode(RouterMode::AutoMoe).await;
                                    router.set_mode(RouterMode::AutoMoe);
                                    active_mode = RouterMode::AutoMoe;
                                }
                                manual_override.remove(&tab.id);
                                let decision = router.route(&tab.url, tab.is_agent_tab);
                                let _ = engine.apply_tab_expert(&tab.id, decision.expert).await;
                                let _ =
                                    engine.run_script(&tab.id, &mode_selection_js("auto")).await;
                            }
                            ManualModeRequest::Pin(expert) => {
                                if expert != febeco_contracts::ExpertKind::Pure
                                    && active_mode == RouterMode::PureLocked
                                {
                                    let _ = engine.set_router_mode(RouterMode::AutoMoe).await;
                                    router.set_mode(RouterMode::AutoMoe);
                                    active_mode = RouterMode::AutoMoe;
                                }
                                manual_override.insert(tab.id.clone(), expert);
                                let _ = engine.apply_tab_expert(&tab.id, expert).await;
                                let _ = engine
                                    .run_script(
                                        &tab.id,
                                        &mode_selection_js(mode_selection_token(expert)),
                                    )
                                    .await;
                            }
                        }
                    }
                }
            }
            ticks += 1;
            if active_mode == RouterMode::AutoMoe && ticks.is_multiple_of(GUARD_EVERY) {
                let stats = tokio::task::spawn_blocking(memory_guard::trim_browser_memory).await;
                let keep: Vec<String> = tabs
                    .iter()
                    .filter(|t| t.active || t.is_agent_tab)
                    .map(|t| t.id.clone())
                    .collect();
                let idle_tabs = tabs.len().saturating_sub(keep.len());
                let policy = memory_guard::MemoryGuardPolicy::default();
                let rss_mb = stats.ok().map(|s| s.after_mb).unwrap_or(0.0);
                if memory_guard::should_discard_idle_tabs(rss_mb, idle_tabs, &policy) {
                    let _ = engine.discard_inactive_tabs(&keep).await;
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(TICK_MS)).await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn bench_mode(
    mode: &str,
    port: u16,
    block_bloat: bool,
    tracker_block: bool,
    turbo: bool,
    parallel: bool,
    urls: &[String],
    runs: usize,
    chrome: Option<PathBuf>,
    headless: bool,
) -> FebecoResult<ModeBench> {
    let mut startup_sum = 0u64;
    let mut nav_sum = 0u64;
    let mut last_pages = Vec::new();
    let mut last_workflow_ms = 0u64;
    let mut last_blocked = 0u64;

    for run_idx in 0..runs {
        let profile = std::env::temp_dir().join(format!(
            "febeco-bench-{mode}-{}-{run_idx}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&profile);

        let cfg = LaunchConfig {
            chrome_path: chrome.clone(),
            profile_dir: profile.clone(),
            port,
            inherit_profile: None,
            block_bloat,
            headless,
            turbo,
            media_boost: false,
            pro_accel: false,
            gpu_tier: None,
            extra_args: Vec::new(),
        };
        let mut browser = launch(cfg).await?;
        startup_sum += browser.info.startup_ms;

        let engine = Arc::new(CdpEngine::connect(port).await?);
        if turbo {
            engine.set_load_mode(LoadMode::Turbo).await?;
        } else {
            engine.set_tracker_blocking(tracker_block).await?;
        }

        let mut pages = Vec::new();
        let last_tab_id: String;

        if parallel {
            let t_all = Instant::now();
            let mut handles = Vec::new();
            for u in urls {
                let eng = engine.clone();
                let u_clone = u.clone();
                handles.push(tokio::spawn(async move {
                    let tab = eng.new_tab(None, true).await?;
                    let t0 = Instant::now();
                    eng.navigate(&tab.id, &u_clone).await?;
                    let nav_ms = t0.elapsed().as_millis() as u64;
                    Ok::<(String, PageTiming), FebecoError>((
                        tab.id,
                        PageTiming {
                            url: u_clone,
                            nav_ms,
                            dom_content_loaded_ms: None,
                            load_event_ms: None,
                        },
                    ))
                }));
            }
            let mut tab_ids = Vec::new();
            for h in handles {
                let (tid, pt) = h
                    .await
                    .map_err(|e| FebecoError::Internal(e.to_string()))??;
                tab_ids.push(tid);
                pages.push(pt);
            }
            nav_sum += t_all.elapsed().as_millis() as u64;
            last_tab_id = tab_ids.pop().unwrap_or_default();
            for tid in tab_ids {
                let _ = engine.close_tab(&tid).await;
            }
        } else {
            let tab = engine.new_tab(None, true).await?;
            let mut run_nav_total = 0u64;
            for u in urls {
                let t0 = Instant::now();
                engine.navigate(&tab.id, u).await?;
                let nav_ms = t0.elapsed().as_millis() as u64;
                run_nav_total += nav_ms;

                let timing_res = engine
                    .run_script(
                        &tab.id,
                        "(() => { const n = performance.getEntriesByType('navigation')[0]; return n ? { dcl: n.domContentLoadedEventEnd, load: n.loadEventEnd } : null; })()",
                    )
                    .await?;
                let dcl = timing_res.value.get("dcl").and_then(|v| v.as_f64());
                let load = timing_res.value.get("load").and_then(|v| v.as_f64());

                pages.push(PageTiming {
                    url: u.clone(),
                    nav_ms,
                    dom_content_loaded_ms: dcl,
                    load_event_ms: load,
                });
            }
            nav_sum += run_nav_total;
            last_tab_id = tab.id;
        }

        if !last_tab_id.is_empty() {
            let wf_start = Instant::now();
            let _snap = engine.snapshot(&last_tab_id).await?;
            let _md = engine.read_markdown(&last_tab_id).await?;
            let _grep = engine.grep_page(&last_tab_id, "a").await?;
            let _eval = engine.run_script(&last_tab_id, "document.title").await?;
            let _shot = engine.screenshot_png(&last_tab_id).await?;
            last_workflow_ms = wf_start.elapsed().as_millis() as u64;
            let _ = engine.close_tab(&last_tab_id).await;
        }

        last_blocked = engine.block_stats().await?.blocked_requests;
        browser.shutdown().await?;
        let _ = std::fs::remove_dir_all(&profile);
        last_pages = pages;
    }

    Ok(ModeBench {
        mode: mode.to_string(),
        avg_startup_ms: startup_sum as f64 / runs as f64,
        avg_total_nav_ms: nav_sum as f64 / runs as f64,
        agent_workflow_ms: last_workflow_ms,
        blocked_requests: last_blocked,
        pages: last_pages,
    })
}

async fn run_benchmark(
    urls: &[String],
    runs: usize,
    chrome: Option<PathBuf>,
    headless: bool,
) -> FebecoResult<BenchReport> {
    let vanilla = bench_mode(
        "vanilla",
        9321,
        false,
        false,
        false,
        false,
        urls,
        runs,
        chrome.clone(),
        headless,
    )
    .await?;
    let v010 = bench_mode(
        "febeco_v010",
        9322,
        true,
        true,
        false,
        false,
        urls,
        runs,
        chrome.clone(),
        headless,
    )
    .await?;
    let turbo_serial = bench_mode(
        "febeco_turbo_serial",
        9323,
        true,
        true,
        true,
        false,
        urls,
        runs,
        chrome.clone(),
        headless,
    )
    .await?;
    let turbo_parallel = bench_mode(
        "febeco_turbo_parallel",
        9324,
        true,
        true,
        true,
        true,
        urls,
        runs,
        chrome,
        headless,
    )
    .await?;

    let turbo_serial_speedup_pct = if vanilla.avg_total_nav_ms > 0.0 {
        ((vanilla.avg_total_nav_ms - turbo_serial.avg_total_nav_ms) / vanilla.avg_total_nav_ms)
            * 100.0
    } else {
        0.0
    };
    let turbo_parallel_speedup_pct = if vanilla.avg_total_nav_ms > 0.0 {
        ((vanilla.avg_total_nav_ms - turbo_parallel.avg_total_nav_ms) / vanilla.avg_total_nav_ms)
            * 100.0
    } else {
        0.0
    };

    Ok(BenchReport {
        runs,
        urls: urls.to_vec(),
        vanilla_chrome: vanilla,
        febeco_v010: v010,
        febeco_turbo_serial: turbo_serial,
        febeco_turbo_parallel: turbo_parallel,
        turbo_serial_speedup_pct,
        turbo_parallel_speedup_pct,
    })
}

#[allow(clippy::too_many_arguments)]
async fn bench_media_mode(
    mode: &str,
    port: u16,
    media_boost: bool,
    gpu_tier: Option<febeco_contracts::GpuTier>,
    urls: &[String],
    runs: usize,
    chrome: Option<PathBuf>,
    headless: bool,
) -> FebecoResult<ModeBench> {
    let mut startup_sum = 0u64;
    let mut nav_sum = 0u64;
    let mut last_pages = Vec::new();
    let mut last_blocked = 0u64;

    for run_idx in 0..runs {
        let profile = std::env::temp_dir().join(format!(
            "febeco-media-bench-{mode}-{}-{run_idx}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&profile);

        let cfg = LaunchConfig {
            chrome_path: chrome.clone(),
            profile_dir: profile.clone(),
            port,
            inherit_profile: None,
            block_bloat: media_boost,
            headless,
            turbo: false,
            media_boost,
            pro_accel: false,
            gpu_tier,
            extra_args: Vec::new(),
        };
        let mut browser = launch(cfg).await?;
        startup_sum += browser.info.startup_ms;

        let engine = CdpEngine::connect(port).await?;
        engine.set_tracker_blocking(media_boost).await?;
        engine.set_media_boost(media_boost).await?;

        let tab = engine.new_tab(None, true).await?;
        let mut pages = Vec::new();
        let mut run_nav_total = 0u64;

        for u in urls {
            let t0 = Instant::now();
            engine.navigate(&tab.id, u).await?;
            let nav_ms = t0.elapsed().as_millis() as u64;
            run_nav_total += nav_ms;

            let timing_res = engine
                .run_script(
                    &tab.id,
                    "(() => { const n = performance.getEntriesByType('navigation')[0]; return n ? { dcl: n.domContentLoadedEventEnd, load: n.loadEventEnd } : null; })()",
                )
                .await?;
            let dcl = timing_res.value.get("dcl").and_then(|v| v.as_f64());
            let load = timing_res.value.get("load").and_then(|v| v.as_f64());

            pages.push(PageTiming {
                url: u.clone(),
                nav_ms,
                dom_content_loaded_ms: dcl,
                load_event_ms: load,
            });
        }
        nav_sum += run_nav_total;
        last_blocked = engine.block_stats().await?.blocked_requests;
        let _ = engine.close_tab(&tab.id).await;
        browser.shutdown().await?;
        let _ = std::fs::remove_dir_all(&profile);
        last_pages = pages;
    }

    Ok(ModeBench {
        mode: mode.to_string(),
        avg_startup_ms: startup_sum as f64 / runs as f64,
        avg_total_nav_ms: nav_sum as f64 / runs as f64,
        agent_workflow_ms: 0,
        blocked_requests: last_blocked,
        pages: last_pages,
    })
}

#[derive(Debug, Serialize)]
struct PoolPageTiming {
    slot_index: usize,
    port: u16,
    url: String,
    nav_ms: u64,
}

#[derive(Debug, Serialize)]
struct PoolSlotStats {
    index: usize,
    port: u16,
    pid: u32,
    startup_ms: u64,
    profile_dir: PathBuf,
    urls_dispatched: usize,
    total_nav_ms: u64,
    avg_nav_ms: f64,
}

async fn run_bench_pool_dispatch(
    pool: &WarmChromePool,
    urls: &[String],
) -> FebecoResult<(u64, Vec<PoolPageTiming>, Vec<PoolSlotStats>)> {
    let port_to_index: HashMap<u16, usize> = pool
        .browsers()
        .iter()
        .enumerate()
        .map(|(idx, b)| (b.info.port, idx))
        .collect();
    let wall_start = Instant::now();
    let mut handles = Vec::with_capacity(urls.len());
    for url in urls {
        let port = pool
            .next_port()
            .ok_or_else(|| FebecoError::Internal("warm chrome pool is empty".into()))?;
        let slot_index = *port_to_index.get(&port).unwrap_or(&0);
        let url_clone = url.clone();
        handles.push(tokio::spawn(async move {
            let engine = CdpEngine::connect(port).await?;
            let tab = engine.new_tab(None, true).await?;
            let t0 = Instant::now();
            let nav_res = engine.navigate(&tab.id, &url_clone).await;
            let nav_ms = t0.elapsed().as_millis() as u64;
            let _ = engine.close_tab(&tab.id).await;
            nav_res?;
            Ok::<PoolPageTiming, FebecoError>(PoolPageTiming {
                slot_index,
                port,
                url: url_clone,
                nav_ms,
            })
        }));
    }

    let mut pages = Vec::with_capacity(handles.len());
    let mut first_err: Option<FebecoError> = None;
    for h in handles {
        match h.await {
            Ok(Ok(pt)) => pages.push(pt),
            Ok(Err(e)) => {
                first_err.get_or_insert(e);
            }
            Err(e) => {
                first_err.get_or_insert(FebecoError::Internal(e.to_string()));
            }
        }
    }
    if let Some(err) = first_err {
        return Err(err);
    }
    let wall_ms = wall_start.elapsed().as_millis() as u64;

    let slot_stats: Vec<PoolSlotStats> = pool
        .browsers()
        .iter()
        .enumerate()
        .map(|(index, browser)| {
            let port = browser.info.port;
            let mut urls_dispatched = 0usize;
            let mut total_nav_ms = 0u64;
            for p in &pages {
                if p.port == port {
                    urls_dispatched += 1;
                    total_nav_ms += p.nav_ms;
                }
            }
            let avg_nav_ms = if urls_dispatched > 0 {
                total_nav_ms as f64 / urls_dispatched as f64
            } else {
                0.0
            };
            PoolSlotStats {
                index,
                port,
                pid: browser.info.pid,
                startup_ms: browser.info.startup_ms,
                profile_dir: browser.info.profile_dir.clone(),
                urls_dispatched,
                total_nav_ms,
                avg_nav_ms,
            }
        })
        .collect();

    Ok((wall_ms, pages, slot_stats))
}

fn print_json(value: &serde_json::Value) -> FebecoResult<()> {
    let text =
        serde_json::to_string_pretty(value).map_err(|e| FebecoError::Internal(e.to_string()))?;
    println!("{text}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_vault_path_and_local_subcommands_parse() {
        let cli = Cli::try_parse_from(["febeco", "mcp"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::Mcp {
                vault_path: None,
                ..
            }
        ));
        let cli = Cli::try_parse_from(["febeco", "mcp", "--vault-path", "v.json"]).unwrap();
        assert!(
            matches!(cli.command, Commands::Mcp { vault_path: Some(ref p), .. } if p == Path::new("v.json"))
        );
        let cli = Cli::try_parse_from([
            "febeco",
            "safety-check",
            "--url",
            "https://example.com",
            "--action",
            "click",
            "--label",
            "Pay",
            "--text",
            "x",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::SafetyCheck { ref label, ref text, field_type: None, .. }
                if label.as_deref() == Some("Pay") && text.as_deref() == Some("x")
        ));
        // --url and --action are required.
        assert!(Cli::try_parse_from(["febeco", "safety-check", "--url", "https://a"]).is_err());
        let cli = Cli::try_parse_from(["febeco", "vault-status"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::VaultStatus { vault_path: None }
        ));
    }

    #[test]
    fn injected_badge_polls_collab_status() {
        let ext = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extension");
        let js = build_badge_injection_js(&ext).unwrap();
        for part in [
            "window.__FEBECO_COLLAB_STATUS__",
            "setInterval(render, 400)",
            "idle: ['febeco', '']",
            "window.__FEBECO_EXPERT__",
            "`febeco - ${expert}`",
            "working: ['febeco · AI 제어 중', 'working']",
            "needs_human: ['febeco · 내 제어 중', 'needs-human']",
            "glow-frame",
            "권한 얻기",
            "AI에 권한 주기",
            "`${detail}\\n${TITLE}`",
            "window.__FEBECO_FIREWALL__",
            "require_approval: ['⚠ 승인 필요'",
            "blocked: ['⛔ 차단됨'",
            "fwBadge.textContent = text",
            "FEBECO 모드 선택",
            "Auto MoE",
            "__FEBECO_MODE_REQ__",
        ] {
            assert!(js.contains(part), "missing {part}");
        }
        assert!(
            !js.contains("업데이트 확인"),
            "floating orb should stay uncluttered; updates belong in settings.html"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_the_browser_holding_a_profile_from_its_singleton_lock() {
        let dir = std::env::temp_dir().join(format!("febeco-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(running_profile_browser(&dir), None);
        let pid = std::process::id();
        std::os::unix::fs::symlink(format!("my-host-{pid}"), dir.join("SingletonLock")).unwrap();
        // The test binary has no --remote-debugging-port, so the port is unknown.
        assert_eq!(running_profile_browser(&dir), Some((pid, None)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn help_and_settings_url_matchers_work() {
        assert!(is_chromium_help_url("chrome://settings/help"));
        assert!(is_chromium_help_url("chrome://settings/help/"));
        assert!(is_chromium_help_url("chrome://help"));
        assert!(!is_chromium_help_url("chrome://settings"));
        assert!(is_febeco_settings_url(
            "file:///usr/share/febeco/extension/settings.html"
        ));
        assert!(is_febeco_settings_url(
            "chrome-extension://abcdef/settings.html"
        ));
        assert!(!is_febeco_settings_url("https://example.com/settings.html"));
    }

    #[test]
    fn parse_mode_request_maps_all_picker_options() {
        use febeco_contracts::ExpertKind;
        assert_eq!(parse_mode_request("auto"), Some(ManualModeRequest::AutoMoe));
        assert_eq!(
            parse_mode_request("pure"),
            Some(ManualModeRequest::Pin(ExpertKind::Pure))
        );
        assert_eq!(
            parse_mode_request("media"),
            Some(ManualModeRequest::Pin(ExpertKind::Media))
        );
        assert_eq!(
            parse_mode_request("social"),
            Some(ManualModeRequest::Pin(ExpertKind::Social))
        );
        assert_eq!(
            parse_mode_request("turbo"),
            Some(ManualModeRequest::Pin(ExpertKind::AgentTurbo))
        );
        assert_eq!(parse_mode_request("unknown"), None);
    }

    #[test]
    fn injected_badge_is_valid_javascript_when_node_is_available() {
        let ext = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extension");
        let js = build_badge_injection_js(&ext).unwrap();
        let file = std::env::temp_dir().join(format!(
            "febeco-badge-{}-{}.js",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        std::fs::write(&file, &js).unwrap();
        let checked = std::process::Command::new("node")
            .arg("--check")
            .arg(&file)
            .output();
        let _ = std::fs::remove_file(&file);
        match checked {
            Ok(out) => assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            ),
            Err(e) => eprintln!("node not available, skipping syntax check: {e}"),
        }
    }

    #[test]
    fn pure_flag_and_bench_memory_parse() {
        let cli = Cli::try_parse_from(["febeco", "start"]).unwrap();
        assert!(matches!(cli.command, Commands::Start { pure: false, .. }));
        let cli = Cli::try_parse_from(["febeco", "start", "--pure"]).unwrap();
        assert!(matches!(cli.command, Commands::Start { pure: true, .. }));
        let cli = Cli::try_parse_from(["febeco", "bench-memory", "--out", "m.json"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::BenchMemory { out: Some(_) }
        ));
    }

    #[test]
    fn bench_capture_arguments_parse() {
        let cli = Cli::try_parse_from(["febeco", "bench-capture"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::BenchCapture {
                iters: 5,
                plugin_dir: None,
                out: None
            }
        ));
    }

    #[test]
    fn memory_guard_and_bench_pool_arguments_parse() {
        let cli = Cli::try_parse_from(["febeco", "memory-guard"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::MemoryGuard {
                port: None,
                threshold_mb,
                force: false,
                trim_only: false,
            } if (threshold_mb - 1500.0).abs() < 1e-9
        ));
        let cli = Cli::try_parse_from([
            "febeco",
            "memory-guard",
            "--port",
            "9222",
            "--threshold-mb",
            "750.5",
            "--force",
            "--trim-only",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::MemoryGuard {
                port: Some(9222),
                threshold_mb,
                force: true,
                trim_only: true,
            } if (threshold_mb - 750.5).abs() < 1e-9
        ));

        let cli = Cli::try_parse_from(["febeco", "bench-pool"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::BenchPool {
                pool_size: None,
                base_port: 9440,
                headless: true,
                pro_accel: false,
                dry_run: false,
                ref urls,
            } if urls.is_empty()
        ));
        let cli = Cli::try_parse_from([
            "febeco",
            "bench-pool",
            "--pool-size",
            "3",
            "--base-port",
            "9500",
            "--headless=false",
            "--pro-accel",
            "--dry-run",
            "--urls",
            "https://a.test,https://b.test",
            "--urls",
            "about:blank",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::BenchPool {
                pool_size: Some(3),
                base_port: 9500,
                headless: false,
                pro_accel: true,
                dry_run: true,
                ref urls,
            } if urls.len() == 2
        ));
    }
}
