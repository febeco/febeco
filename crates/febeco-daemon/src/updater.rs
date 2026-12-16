//! Cross-platform (Linux & Windows) release updater for Febeco Browser.
//!
//! Fetches release metadata from Gitea/GitHub Releases API (or custom manifest
//! via `FEBECO_UPDATE_URL`), compares SemVer against `CARGO_PKG_VERSION`,
//! downloads and SHA-256 verifies the matching OS artifact in the background,
//! and spawns a detached apply-and-restart helper when the user clicks
//! "재시작하여 업데이트" or runs `febeco update --apply`.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::process::Command;

pub const DEFAULT_UPDATE_URL: &str = "https://febeco.app/releases/latest.json";

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Downloading,
    Ready,
    Applying,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateStatus {
    pub state: UpdatePhase,
    pub current: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl UpdateStatus {
    pub fn idle() -> Self {
        Self {
            state: UpdatePhase::Idle,
            current: CURRENT_VERSION.to_owned(),
            latest: None,
            artifact: None,
            release_url: None,
            message: None,
        }
    }

    pub fn to_window_js(&self) -> String {
        let json = serde_json::to_string(self).unwrap_or_else(|_| "{}".to_owned());
        let attr_escaped = serde_json::to_string(&json).unwrap_or_else(|_| "\"{}\"".to_owned());
        format!(
            "window.__FEBECO_UPDATE__ = {json}; if (document.documentElement) document.documentElement.setAttribute('data-febeco-update', {attr_escaped});"
        )
    }
}

#[derive(Debug, Clone, Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ReleasePayload {
    #[serde(default)]
    tag_name: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateRequest {
    Check,
    Restart,
}

pub fn parse_update_request(raw: &str) -> Option<UpdateRequest> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "check" => Some(UpdateRequest::Check),
        "restart" | "apply" => Some(UpdateRequest::Restart),
        _ => None,
    }
}

/// Parses a SemVer string like `"v0.8.2"` or `"0.8.2-beta.1"` into `(major, minor, patch)`.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Parses a standard `sha256sum` file (`<64-hex>  <filename>`) for `target_name`.
pub fn extract_expected_sha256(sums_text: &str, target_name: &str) -> Option<String> {
    for line in sums_text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        let base = Path::new(name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(name);
        if base.eq_ignore_ascii_case(target_name)
            && hash.len() == 64
            && hash.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Pure-Rust FIPS-180-4 SHA-256 digest (lowercase hex) with zero external crates.
pub fn sha256_bytes(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, slot) in w.iter_mut().take(16).enumerate() {
            let j = i * 4;
            *slot = u32::from_be_bytes([chunk[j], chunk[j + 1], chunk[j + 2], chunk[j + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(sha256_bytes(&bytes))
}

pub fn update_feed_url() -> String {
    std::env::var("FEBECO_UPDATE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_UPDATE_URL.to_owned())
}

fn curl_bin() -> &'static str {
    if cfg!(windows) {
        "curl.exe"
    } else {
        "curl"
    }
}

async fn http_get_text(url: &str, timeout_secs: u64) -> Result<String, String> {
    let mut cmd = Command::new(curl_bin());
    cmd.args([
        "-fsSL",
        "--max-time",
        &timeout_secs.to_string(),
        "-H",
        "Accept: application/json",
        "-H",
        &format!("User-Agent: FebecoBrowser/{CURRENT_VERSION}"),
        url,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let out = cmd
        .output()
        .await
        .map_err(|e| format!("curl launch failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("HTTP fetch failed: {}", err.trim()));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("invalid UTF-8 response: {e}"))
}

async fn http_download_file(url: &str, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("mkdir failed: {e}"))?;
    }
    let part = dest.with_extension("part");
    let _ = tokio::fs::remove_file(&part).await;

    let mut cmd = Command::new(curl_bin());
    cmd.args([
        "-fsSL",
        "--retry",
        "2",
        "--max-time",
        "300",
        "-H",
        &format!("User-Agent: FebecoBrowser/{CURRENT_VERSION}"),
        "-o",
    ])
    .arg(&part)
    .arg(url)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let out = cmd
        .output()
        .await
        .map_err(|e| format!("curl download failed: {e}"))?;
    if !out.status.success() {
        let _ = tokio::fs::remove_file(&part).await;
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("download failed: {}", err.trim()));
    }
    tokio::fs::rename(&part, dest)
        .await
        .map_err(|e| format!("rename failed: {e}"))?;
    Ok(())
}

fn is_system_linux_install() -> bool {
    std::env::current_exe()
        .ok()
        .is_some_and(|p| p.starts_with("/usr/"))
}

fn select_platform_asset(
    assets: &[ReleaseAsset],
    is_windows: bool,
    prefer_deb: bool,
) -> Option<&ReleaseAsset> {
    if is_windows {
        assets
            .iter()
            .find(|a| {
                let lower = a.name.to_ascii_lowercase();
                lower.starts_with("febecosetup-") && lower.ends_with(".exe")
            })
            .or_else(|| {
                assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with("-x64.exe"))
            })
    } else if prefer_deb {
        assets
            .iter()
            .find(|a| a.name.ends_with("-linux-x64.deb"))
            .or_else(|| {
                assets
                    .iter()
                    .find(|a| a.name.ends_with("-linux-x64.tar.gz"))
            })
    } else {
        assets
            .iter()
            .find(|a| a.name.ends_with("-linux-x64.tar.gz"))
            .or_else(|| assets.iter().find(|a| a.name.ends_with("-linux-x64.deb")))
    }
}

fn updates_dir() -> PathBuf {
    crate::febeco_data_dir().join("updates")
}

/// Checks the update feed, downloads & SHA-256 verifies the platform artifact if
/// a newer SemVer release exists, and updates `shared_state` as it progresses.
pub async fn check_and_stage_update(
    shared_state: Arc<Mutex<UpdateStatus>>,
    download_if_available: bool,
) -> UpdateStatus {
    {
        let mut st = shared_state.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(
            st.state,
            UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Applying
        ) {
            return st.clone();
        }
        st.state = UpdatePhase::Checking;
        st.message = None;
    }

    let feed = update_feed_url();
    let payload: ReleasePayload = match http_get_text(&feed, 12).await {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(p) => p,
            Err(e) => {
                return set_error(&shared_state, format!("릴리즈 정보 파싱 실패: {e}"));
            }
        },
        Err(e) => {
            return set_error(&shared_state, format!("업데이트 서버 연결 실패: {e}"));
        }
    };

    let raw_ver = payload
        .tag_name
        .as_deref()
        .or(payload.version.as_deref())
        .unwrap_or_default()
        .trim();
    let clean_ver = raw_ver.trim_start_matches(['v', 'V']).to_owned();
    if parse_semver(&clean_ver).is_none() {
        return set_error(&shared_state, format!("잘못된 버전 형식: {raw_ver}"));
    }

    if !is_newer_version(CURRENT_VERSION, &clean_ver) {
        let done = UpdateStatus {
            state: UpdatePhase::UpToDate,
            current: CURRENT_VERSION.to_owned(),
            latest: Some(clean_ver),
            artifact: None,
            release_url: payload.html_url,
            message: Some("최신 버전을 사용 중입니다".to_owned()),
        };
        *shared_state.lock().unwrap_or_else(|e| e.into_inner()) = done.clone();
        return done;
    }

    let prefer_deb = !cfg!(windows) && is_system_linux_install();
    let Some(asset) = select_platform_asset(&payload.assets, cfg!(windows), prefer_deb) else {
        return set_error(
            &shared_state,
            format!("v{clean_ver} 플랫폼 설치 파일을 찾을 수 없습니다"),
        );
    };

    let target_path = updates_dir().join(&clean_ver).join(&asset.name);
    let expected_sha = if let Some(sums_asset) = payload
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
    {
        http_get_text(&sums_asset.browser_download_url, 12)
            .await
            .ok()
            .and_then(|txt| extract_expected_sha256(&txt, &asset.name))
    } else {
        None
    };

    // Reuse already-staged verified file if present.
    if target_path.is_file() {
        let valid = match &expected_sha {
            Some(exp) => sha256_file(&target_path)
                .map(|actual| actual.eq_ignore_ascii_case(exp))
                .unwrap_or(false),
            None => true,
        };
        if valid {
            let ready = UpdateStatus {
                state: UpdatePhase::Ready,
                current: CURRENT_VERSION.to_owned(),
                latest: Some(clean_ver),
                artifact: Some(target_path.to_string_lossy().into_owned()),
                release_url: payload.html_url,
                message: Some("업데이트 준비 완료 — 재시작하여 적용하세요".to_owned()),
            };
            *shared_state.lock().unwrap_or_else(|e| e.into_inner()) = ready.clone();
            return ready;
        }
    }

    if !download_if_available {
        let avail = UpdateStatus {
            state: UpdatePhase::Idle,
            current: CURRENT_VERSION.to_owned(),
            latest: Some(clean_ver),
            artifact: None,
            release_url: payload.html_url,
            message: Some("새 업데이트가 있습니다".to_owned()),
        };
        *shared_state.lock().unwrap_or_else(|e| e.into_inner()) = avail.clone();
        return avail;
    }

    {
        let mut st = shared_state.lock().unwrap_or_else(|e| e.into_inner());
        st.state = UpdatePhase::Downloading;
        st.latest = Some(clean_ver.clone());
        st.release_url = payload.html_url.clone();
        st.message = Some(format!("v{clean_ver} 다운로드 중..."));
    }

    if let Err(e) = http_download_file(&asset.browser_download_url, &target_path).await {
        return set_error(&shared_state, format!("다운로드 실패: {e}"));
    }

    if let Some(exp) = &expected_sha {
        match sha256_file(&target_path) {
            Ok(actual) if actual.eq_ignore_ascii_case(exp) => {}
            Ok(actual) => {
                let _ = tokio::fs::remove_file(&target_path).await;
                return set_error(
                    &shared_state,
                    format!("SHA-256 무결성 검증 실패 (expected {exp}, got {actual})"),
                );
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&target_path).await;
                return set_error(&shared_state, format!("SHA-256 읽기 실패: {e}"));
            }
        }
    }

    let ready = UpdateStatus {
        state: UpdatePhase::Ready,
        current: CURRENT_VERSION.to_owned(),
        latest: Some(clean_ver),
        artifact: Some(target_path.to_string_lossy().into_owned()),
        release_url: payload.html_url,
        message: Some("업데이트 준비 완료 — 재시작하여 적용하세요".to_owned()),
    };
    *shared_state.lock().unwrap_or_else(|e| e.into_inner()) = ready.clone();
    ready
}

fn set_error(shared_state: &Arc<Mutex<UpdateStatus>>, msg: String) -> UpdateStatus {
    let err = UpdateStatus {
        state: UpdatePhase::Error,
        current: CURRENT_VERSION.to_owned(),
        latest: None,
        artifact: None,
        release_url: None,
        message: Some(msg),
    };
    *shared_state.lock().unwrap_or_else(|e| e.into_inner()) = err.clone();
    err
}

#[derive(Debug, Clone)]
pub struct RelaunchPlan {
    pub daemon_pid: u32,
    pub port: u16,
    pub pro_accel: bool,
    pub pure: bool,
    pub urls: Vec<String>,
}

/// Spawns a detached OS-native helper that waits for the current daemon/browser
/// to exit, installs the verified update artifact, and relaunches `febeco-browser`
/// with preserved flags and open tab URLs.
pub fn spawn_apply_and_restart(artifact: &Path, plan: &RelaunchPlan) -> Result<(), String> {
    if !artifact.is_file() {
        return Err(format!("update artifact missing: {}", artifact.display()));
    }
    #[cfg(unix)]
    {
        spawn_linux_apply_helper(artifact, plan)
    }
    #[cfg(windows)]
    {
        spawn_windows_apply_helper(artifact, plan)
    }
}

#[cfg(unix)]
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(unix)]
fn spawn_linux_apply_helper(artifact: &Path, plan: &RelaunchPlan) -> Result<(), String> {
    let helper_path = std::env::temp_dir().join(format!("febeco-update-{}.sh", std::process::id()));
    let artifact_q = shell_quote(&artifact.to_string_lossy());
    let is_deb = artifact.extension().and_then(|e| e.to_str()) == Some("deb");

    let mut args = Vec::new();
    if plan.port != 9222 {
        args.push(format!("--port {}", plan.port));
    }
    if plan.pro_accel {
        args.push("--pro-accel".to_owned());
    }
    if plan.pure {
        args.push("--pure".to_owned());
    }
    for url in plan.urls.iter().take(12) {
        if url.starts_with("http://") || url.starts_with("https://") {
            args.push(shell_quote(url));
        }
    }
    let relaunch_args = args.join(" ");

    let install_step = if is_deb {
        format!(
            "if command -v pkexec >/dev/null 2>&1; then\n  pkexec dpkg -i {artifact_q}\nelse\n  dpkg -i {artifact_q}\nfi"
        )
    } else {
        format!(
            "TMPD=$(mktemp -d /tmp/febeco-apply.XXXXXX)\ntar -xzf {artifact_q} -C \"$TMPD\"\nbash \"$TMPD/install.sh\"\nrm -rf \"$TMPD\""
        )
    };

    let browser_bin = if is_deb {
        "/usr/bin/febeco-browser".to_owned()
    } else {
        let home = std::env::var("HOME").unwrap_or_default();
        format!("{home}/.local/bin/febeco-browser")
    };
    let browser_q = shell_quote(&browser_bin);
    let helper_q = shell_quote(&helper_path.to_string_lossy());

    let script = format!(
        "#!/usr/bin/env bash\nset -u\nfor _ in $(seq 1 40); do\n  kill -0 {pid} 2>/dev/null || break\n  sleep 0.2\ndone\n{install_step}\nnohup {browser_q} {relaunch_args} >/dev/null 2>&1 &\nrm -f {helper_q}\n",
        pid = plan.daemon_pid
    );

    std::fs::write(&helper_path, script).map_err(|e| format!("write helper failed: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&helper_path, std::fs::Permissions::from_mode(0o700));
    }

    std::process::Command::new("setsid")
        .arg("bash")
        .arg(&helper_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .or_else(|_| {
            std::process::Command::new("bash")
                .arg(&helper_path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        })
        .map_err(|e| format!("spawn apply helper failed: {e}"))?;
    Ok(())
}

#[cfg(windows)]
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg(windows)]
fn spawn_windows_apply_helper(artifact: &Path, plan: &RelaunchPlan) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    let helper_path =
        std::env::temp_dir().join(format!("febeco-update-{}.ps1", std::process::id()));
    let artifact_q = ps_quote(&artifact.to_string_lossy());
    let helper_q = ps_quote(&helper_path.to_string_lossy());

    let mut arg_list = Vec::new();
    if plan.port != 9222 {
        arg_list.push(ps_quote("--port"));
        arg_list.push(ps_quote(&plan.port.to_string()));
    }
    if plan.pro_accel {
        arg_list.push(ps_quote("--pro-accel"));
    }
    if plan.pure {
        arg_list.push(ps_quote("--pure"));
    }
    for url in plan.urls.iter().take(12) {
        if url.starts_with("http://") || url.starts_with("https://") {
            arg_list.push(ps_quote(url));
        }
    }
    let relaunch_line = if arg_list.is_empty() {
        "Start-Process -FilePath $browser".to_owned()
    } else {
        format!(
            "Start-Process -FilePath $browser -ArgumentList @({})",
            arg_list.join(", ")
        )
    };

    let script = format!(
        "$ErrorActionPreference = 'SilentlyContinue'\n\
for ($i = 0; $i -lt 40; $i++) {{\n  if (-not (Get-Process -Id {pid} -ErrorAction SilentlyContinue)) {{ break }}\n  Start-Sleep -Milliseconds 200\n}}\n\
Start-Process -FilePath {artifact_q} -ArgumentList '/SILENT','/CLOSEAPPLICATIONS','/NORESTART' -Wait\n\
$candidates = @(\"$env:ProgramFiles\\Febeco\\febeco-browser.exe\", \"$env:LOCALAPPDATA\\Febeco\\febeco-browser.exe\")\n\
$browser = $candidates | Where-Object {{ Test-Path $_ }} | Select-Object -First 1\n\
if ($browser) {{ {relaunch_line} }}\n\
Remove-Item -Force {helper_q} -ErrorAction SilentlyContinue\n",
        pid = plan.daemon_pid
    );

    std::fs::write(&helper_path, script).map_err(|e| format!("write helper failed: {e}"))?;
    std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&helper_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()
        .map_err(|e| format!("spawn windows apply helper failed: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn semver_comparison_handles_v_prefix_and_prerelease() {
        assert!(is_newer_version("0.8.1", "v0.8.2"));
        assert!(is_newer_version("0.8.1", "0.9.0"));
        assert!(is_newer_version("0.8.1", "1.0.0"));
        assert!(!is_newer_version("0.8.1", "v0.8.1"));
        assert!(!is_newer_version("0.8.1", "0.8.0"));
        assert!(!is_newer_version("0.8.1", "not-a-ver"));
    }

    #[test]
    fn extracts_sha256_from_standard_checksum_file() {
        let sums = "\
1aff47807ad0d8d19f432cfe70df9ceca308673f3bdc36e25d8bd4d4d91925b7  FebecoSetup-0.8.2-x64.exe\n\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa *febeco-0.8.2-linux-x64.deb\n";
        assert_eq!(
            extract_expected_sha256(sums, "FebecoSetup-0.8.2-x64.exe").as_deref(),
            Some("1aff47807ad0d8d19f432cfe70df9ceca308673f3bdc36e25d8bd4d4d91925b7")
        );
        assert_eq!(
            extract_expected_sha256(sums, "febeco-0.8.2-linux-x64.deb").as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert_eq!(extract_expected_sha256(sums, "other.tar.gz"), None);
    }

    #[test]
    fn selects_correct_asset_for_platform_and_install_type() {
        let assets = vec![
            ReleaseAsset {
                name: "febeco-0.8.2-linux-x64.deb".into(),
                browser_download_url: "https://example/deb".into(),
            },
            ReleaseAsset {
                name: "febeco-0.8.2-linux-x64.tar.gz".into(),
                browser_download_url: "https://example/tar".into(),
            },
            ReleaseAsset {
                name: "FebecoSetup-0.8.2-x64.exe".into(),
                browser_download_url: "https://example/exe".into(),
            },
        ];
        assert_eq!(
            select_platform_asset(&assets, true, false).unwrap().name,
            "FebecoSetup-0.8.2-x64.exe"
        );
        assert_eq!(
            select_platform_asset(&assets, false, true).unwrap().name,
            "febeco-0.8.2-linux-x64.deb"
        );
        assert_eq!(
            select_platform_asset(&assets, false, false).unwrap().name,
            "febeco-0.8.2-linux-x64.tar.gz"
        );
    }

    #[test]
    fn update_request_tokens_parse() {
        assert_eq!(parse_update_request("check"), Some(UpdateRequest::Check));
        assert_eq!(
            parse_update_request("restart"),
            Some(UpdateRequest::Restart)
        );
        assert_eq!(parse_update_request("apply"), Some(UpdateRequest::Restart));
        assert_eq!(parse_update_request("nope"), None);
    }
}
