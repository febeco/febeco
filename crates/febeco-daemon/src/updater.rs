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

/// Returns 16 lowercase hex chars of randomness for unpredictable file names.
/// Prefers `/dev/urandom`; falls back to std's randomly seeded `RandomState`.
#[cfg(unix)]
fn random_suffix() -> String {
    use std::io::Read;
    let mut buf = [0u8; 8];
    let from_os = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .is_ok();
    if !from_os {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        let mut h = RandomState::new().build_hasher();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        h.write_u128(nanos);
        h.write_u32(std::process::id());
        buf = h.finish().to_le_bytes();
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// Effective uid of this process (owner of `/proc/self`), without `libc`.
#[cfg(unix)]
fn current_uid() -> Result<u32, String> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self")
        .map(|m| m.uid())
        .map_err(|e| format!("cannot determine current uid: {e}"))
}

/// Resolves `dir` and verifies that nobody but `uid` (or root) can replace it
/// or any entry inside it:
/// - the path is absolute and canonicalized; no component may be a symlink
///   when re-checked with `symlink_metadata`;
/// - every ancestor is a directory owned by root or `uid`, and is either not
///   group/other-writable or is sticky (like `/tmp`, where others cannot
///   rename/delete entries they do not own);
/// - the final directory is owned by exactly `uid` and has no group/other
///   permission bits at all (mode `0o700`-style), so others cannot even list
///   or traverse it.
///
/// Returns the canonical path, which is the only path that should be used.
#[cfg(unix)]
fn verify_private_dir(dir: &Path, uid: u32) -> Result<PathBuf, String> {
    verify_dir_chain(dir, uid, true)
}

/// Like [`verify_private_dir`], but the final directory only has to be
/// *unreplaceable* rather than private: owned by `uid` or root and not
/// group/other writable (no sticky exemption). Others may read/traverse it
/// (e.g. a `0755` `$HOME/febeco` created by the downloader under umask 022).
/// Used for the parent of the helper dir, which is then tightened itself.
#[cfg(unix)]
fn verify_unreplaceable_dir(dir: &Path, uid: u32) -> Result<PathBuf, String> {
    verify_dir_chain(dir, uid, false)
}

#[cfg(unix)]
fn verify_dir_chain(dir: &Path, uid: u32, private_final: bool) -> Result<PathBuf, String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    if !dir.is_absolute() {
        return Err(format!("helper dir is not absolute: {}", dir.display()));
    }
    let canonical = std::fs::canonicalize(dir)
        .map_err(|e| format!("resolve helper dir {} failed: {e}", dir.display()))?;
    let ancestors: Vec<&Path> = canonical.ancestors().collect();
    // `ancestors()` yields the path itself first and `/` last; walk top-down.
    for (idx, component) in ancestors.iter().rev().enumerate() {
        let is_final = idx + 1 == ancestors.len();
        let shown = component.display();
        let meta = match std::fs::symlink_metadata(component) {
            Ok(meta) => meta,
            Err(e) => return Err(format!("stat {shown}: {e}")),
        };
        let mode = meta.permissions().mode();
        let owner = meta.uid();
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(format!("{shown} is not a plain directory"));
        }
        let problem = if is_final && !private_final {
            if owner != 0 && owner != uid {
                Some(format!("owned by uid {owner}"))
            } else if mode & 0o022 != 0 {
                Some(format!("group/other writable ({mode:o})"))
            } else {
                None
            }
        } else if is_final {
            if owner != uid {
                Some(format!("owned by uid {owner}, not {uid}"))
            } else if mode & 0o077 != 0 {
                Some(format!("group/other accessible ({mode:o})"))
            } else {
                None
            }
        } else if owner != 0 && owner != uid {
            Some(format!("ancestor owned by uid {owner}"))
        } else if mode & 0o022 != 0 && mode & 0o1000 == 0 {
            Some(format!(
                "ancestor writable by others, not sticky ({mode:o})"
            ))
        } else {
            None
        };
        if let Some(problem) = problem {
            return Err(format!("unsafe helper dir {shown}: {problem}"));
        }
    }
    Ok(canonical)
}

/// Per-user directory for the update helper script: `$XDG_RUNTIME_DIR` when it
/// passes [`verify_private_dir`], otherwise `<febeco data dir>/updates` (only
/// when `HOME`/`LOCALAPPDATA` is set, so never a `/tmp` based fallback), which
/// must pass the same check. Never the shared `/tmp`.
#[cfg(unix)]
fn helper_script_dir() -> Result<PathBuf, String> {
    let uid = current_uid()?;
    let mut xdg_err = None;
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        match verify_private_dir(Path::new(&runtime), uid) {
            Ok(dir) => return Ok(dir),
            Err(e) => xdg_err = Some(e),
        }
    }
    if std::env::var_os("HOME").is_none() && std::env::var_os("LOCALAPPDATA").is_none() {
        return Err(format!(
            "no private dir for update helper (XDG_RUNTIME_DIR: {}; HOME unset)",
            xdg_err.unwrap_or_else(|| "unset".to_owned())
        ));
    }
    prepare_private_subdir(&updates_dir(), uid)
}

/// Creates (mode 0o700) or tightens `dir` and verifies it is private. Its
/// parent (e.g. `$HOME/febeco`, possibly `0755` from the downloader) only has
/// to be unreplaceable by others; it is not required to be private itself.
#[cfg(unix)]
fn prepare_private_subdir(dir: &Path, uid: u32) -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    if !dir.is_absolute() {
        return Err(format!("helper dir is not absolute: {}", dir.display()));
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("create helper dir failed: {e}"))?;
    let name = dir
        .file_name()
        .ok_or_else(|| format!("helper dir has no name: {}", dir.display()))?;
    let parent = dir
        .parent()
        .ok_or_else(|| format!("helper dir has no parent: {}", dir.display()))?;
    // Verify the parent chain *before* touching `updates`: once the parent and
    // all its ancestors are not writable by anyone but us/root, nobody else can
    // swap `updates` for a symlink between the checks and the chmod below.
    // The parent itself may be readable by others (e.g. 0755 under umask 022);
    // only `updates` must be private.
    let parent = verify_unreplaceable_dir(parent, uid)?;
    let dir = parent.join(name);
    tighten_owned_dir(&dir, uid)?;
    verify_private_dir(&dir, uid)
}

/// Tightens a pre-existing directory we own (e.g. created by the downloader
/// with the default umask) to drop group/other bits. Never follows a symlink:
/// the path is `lstat`ed, opened, and the opened handle must be the same inode
/// (dev/ino) before `fchmod` is applied to the handle, not the path.
/// Anything that is not a plain directory owned by `uid` is left untouched
/// (and rejected later by [`verify_private_dir`]).
#[cfg(unix)]
fn tighten_owned_dir(dir: &Path, uid: u32) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let Ok(lmeta) = std::fs::symlink_metadata(dir) else {
        return Ok(());
    };
    if lmeta.file_type().is_symlink() || !lmeta.is_dir() || lmeta.uid() != uid {
        return Ok(());
    }
    if lmeta.permissions().mode() & 0o077 == 0 {
        return Ok(());
    }
    let handle = std::fs::File::open(dir)
        .map_err(|e| format!("open helper dir {} failed: {e}", dir.display()))?;
    let fmeta = handle
        .metadata()
        .map_err(|e| format!("stat helper dir {} failed: {e}", dir.display()))?;
    if fmeta.dev() != lmeta.dev() || fmeta.ino() != lmeta.ino() || !fmeta.is_dir() {
        return Err(format!("helper dir {} changed during check", dir.display()));
    }
    let mode = fmeta.permissions().mode();
    handle
        .set_permissions(std::fs::Permissions::from_mode(mode & 0o7700))
        .map_err(|e| format!("tighten helper dir {} failed: {e}", dir.display()))
}

/// Atomically creates the helper script in `dir` with `create_new` + mode 0o700
/// (O_CREAT|O_EXCL: never follows or overwrites an existing file/symlink).
/// On a name collision the next candidate name is tried; other errors abort.
/// The open handle is returned so the caller can run exactly this inode
/// (via stdin) instead of reopening the path.
#[cfg(unix)]
fn create_helper_script_with_names(
    dir: &Path,
    script: &str,
    names: impl IntoIterator<Item = String>,
) -> Result<(PathBuf, std::fs::File), String> {
    create_helper_script_with_mode(dir, script, names, 0o700)
}

/// Like [`create_helper_script_with_names`], but `create_mode` is what is
/// passed to `open(O_CREAT|O_EXCL)`. The process umask may strip bits from it
/// (e.g. umask 0o477 drops owner read, so `bash /dev/stdin` could not reopen
/// the script and the update would silently never run). The mode is therefore
/// forced to exactly 0o700 on the *open handle* (`fchmod`, never the path)
/// before anything is written, and verified; on failure the file is removed.
/// Tests pass a restrictive `create_mode` to simulate a hostile umask.
#[cfg(unix)]
fn create_helper_script_with_mode(
    dir: &Path,
    script: &str,
    names: impl IntoIterator<Item = String>,
    create_mode: u32,
) -> Result<(PathBuf, std::fs::File), String> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    for name in names {
        let path = dir.join(name);
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(create_mode)
            .open(&path)
        {
            Ok(mut file) => {
                let mut prepare = || -> Result<(), String> {
                    file.set_permissions(std::fs::Permissions::from_mode(0o700))
                        .map_err(|e| format!("set helper mode failed: {e}"))?;
                    let meta = file
                        .metadata()
                        .map_err(|e| format!("stat helper failed: {e}"))?;
                    let mode = meta.permissions().mode() & 0o7777;
                    if mode != 0o700 {
                        return Err(format!("helper mode is {mode:o}, expected 700"));
                    }
                    file.write_all(script.as_bytes())
                        .and_then(|()| file.sync_all())
                        .map_err(|e| format!("write helper failed: {e}"))
                };
                if let Err(e) = prepare() {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                return Ok((path, file));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("create helper failed: {e}")),
        }
    }
    Err("create helper failed: no free file name".to_owned())
}

#[cfg(unix)]
fn create_helper_script(dir: &Path, script: &str) -> Result<(PathBuf, std::fs::File), String> {
    let pid = std::process::id();
    let make_name = |_: u32| format!("febeco-update-{pid}-{}.sh", random_suffix());
    create_helper_script_with_names(dir, script, (0..8).map(make_name))
}

#[cfg(unix)]
fn spawn_linux_apply_helper(artifact: &Path, plan: &RelaunchPlan) -> Result<(), String> {
    let helper_dir = helper_script_dir()?;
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

    // The helper is run as `bash /dev/stdin <path>` with stdin = the file handle
    // we created, so bash reads exactly that inode even if the path were
    // swapped afterwards. It then detaches stdin and deletes itself via "$1".
    let script = format!(
        "#!/usr/bin/env bash\nexec </dev/null\nset -u\nfor _ in $(seq 1 40); do\n  kill -0 {pid} 2>/dev/null || break\n  sleep 0.2\ndone\n{install_step}\nnohup {browser_q} {relaunch_args} >/dev/null 2>&1 &\nrm -f -- \"$1\"\n",
        pid = plan.daemon_pid
    );

    let (helper_path, helper_file) = create_helper_script(&helper_dir, &script)?;
    let fallback_file = match helper_file.try_clone() {
        Ok(f) => f,
        Err(e) => {
            // Never leave the helper (it carries tab URLs) behind on disk.
            drop(helper_file);
            let _ = std::fs::remove_file(&helper_path);
            return Err(format!("dup helper handle failed: {e}"));
        }
    };

    let spawned = std::process::Command::new("setsid")
        .arg("bash")
        .arg("/dev/stdin")
        .arg(&helper_path)
        .stdin(Stdio::from(helper_file))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .or_else(|_| {
            std::process::Command::new("bash")
                .arg("/dev/stdin")
                .arg(&helper_path)
                .stdin(Stdio::from(fallback_file))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        });
    if let Err(e) = spawned {
        let _ = std::fs::remove_file(&helper_path);
        return Err(format!("spawn apply helper failed: {e}"));
    }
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

    #[cfg(unix)]
    fn fresh_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "febeco-updater-test-{tag}-{}-{}",
            std::process::id(),
            random_suffix()
        ));
        std::fs::create_dir(&dir).expect("create test dir");
        dir
    }

    #[cfg(unix)]
    #[test]
    fn helper_script_is_created_owner_only_with_random_name() {
        use std::os::unix::fs::PermissionsExt;
        let dir = fresh_test_dir("perm");
        let (a, _fa) = create_helper_script(&dir, "echo hi\n").unwrap();
        let (b, _fb) = create_helper_script(&dir, "echo hi\n").unwrap();
        assert_ne!(a, b, "names must be randomized");
        assert!(a.starts_with(&dir));
        let mode = std::fs::metadata(&a).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "no group/other access: {mode:o}");
        assert_eq!(mode & 0o700, 0o700, "owner rwx: {mode:o}");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "echo hi\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn helper_script_never_follows_or_overwrites_existing_paths() {
        use std::fs::{read_to_string, symlink_metadata, write};
        use std::os::unix::fs::symlink;
        let dir = fresh_test_dir("nofollow");
        let victim = dir.join("victim.txt");
        write(&victim, "original").unwrap();
        write(dir.join("taken.sh"), "existing").unwrap();
        symlink(&victim, dir.join("link.sh")).unwrap();
        let dangling = dir.join("should-not-exist");
        symlink(&dangling, dir.join("dangling.sh")).unwrap();

        let names = ["taken.sh", "link.sh", "dangling.sh", "free.sh"];
        let created = create_helper_script_with_names(&dir, "x", names.map(String::from));
        assert_eq!(created.map(|(p, _)| p), Ok(dir.join("free.sh")));
        assert_eq!(read_to_string(&victim).unwrap(), "original");
        assert_eq!(read_to_string(dir.join("taken.sh")).unwrap(), "existing");
        let link_meta = symlink_metadata(dir.join("link.sh")).unwrap();
        assert!(link_meta.file_type().is_symlink());
        assert!(!dangling.exists());

        // All candidates occupied -> error, nothing touched.
        let names = ["taken.sh", "link.sh", "dangling.sh"];
        let res = create_helper_script_with_names(&dir, "x", names.map(String::from));
        assert!(res.is_err());
        assert_eq!(read_to_string(&victim).unwrap(), "original");
        assert!(!dangling.exists());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    fn private_test_dir(tag: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = fresh_test_dir(tag);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn private_dir_check_accepts_owned_dir_and_returns_canonical_path() {
        let uid = current_uid().unwrap();
        let dir = private_test_dir("okdir");
        let canonical = std::fs::canonicalize(&dir).unwrap();
        assert_eq!(verify_private_dir(&dir, uid), Ok(canonical.clone()));

        // A symlink to a good dir resolves to the target; only the target is used.
        let link_parent = private_test_dir("oklink");
        let link = link_parent.join("rt");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert_eq!(verify_private_dir(&link, uid), Ok(canonical));

        std::fs::remove_dir_all(&link_parent).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn private_dir_check_rejects_unsafe_dirs() {
        fn set_mode(p: &Path, m: u32) {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        }
        let uid = current_uid().unwrap();

        // Relative path.
        assert!(verify_private_dir(Path::new("relative/dir"), uid).is_err());

        // Final dir writable by group/other.
        let dir = private_test_dir("wfinal");
        set_mode(&dir, 0o777);
        assert!(verify_private_dir(&dir, uid).is_err());
        // Final dir readable/traversable by others (e.g. a 0755 XDG_RUNTIME_DIR):
        // others could list helper names, so it is not "private".
        for loose in [0o755, 0o750, 0o705, 0o701, 0o710] {
            set_mode(&dir, loose);
            assert!(verify_private_dir(&dir, uid).is_err(), "{loose:o}");
        }
        set_mode(&dir, 0o700);

        // Final dir owned by someone else (simulated with a different uid).
        assert!(verify_private_dir(&dir, uid.wrapping_add(1)).is_err());

        // Ancestor writable by others without sticky bit: entries could be swapped.
        let inner = dir.join("inner");
        std::fs::create_dir(&inner).unwrap();
        set_mode(&inner, 0o700);
        set_mode(&dir, 0o777);
        assert!(verify_private_dir(&inner, uid).is_err());
        // Same ancestor with the sticky bit (like /tmp) is acceptable.
        set_mode(&dir, 0o1777);
        assert!(verify_private_dir(&inner, uid).is_ok());
        set_mode(&dir, 0o700);

        // Symlink pointing at an unsafe (world-writable) dir.
        let open = dir.join("open");
        std::fs::create_dir(&open).unwrap();
        set_mode(&open, 0o777);
        let link = dir.join("link");
        std::os::unix::fs::symlink(&open, &link).unwrap();
        assert!(verify_private_dir(&link, uid).is_err());

        // Not a directory.
        let file = dir.join("file");
        std::fs::write(&file, "x").unwrap();
        assert!(verify_private_dir(&file, uid).is_err());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn tighten_owned_dir_never_follows_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        fn mode_of(p: &Path) -> u32 {
            use std::os::unix::fs::PermissionsExt;
            std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777
        }
        let uid = current_uid().unwrap();
        let dir = private_test_dir("tighten");

        // A loose dir we own is tightened to drop group/other bits.
        let loose = dir.join("updates");
        std::fs::create_dir(&loose).unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(tighten_owned_dir(&loose, uid), Ok(()));
        assert_eq!(mode_of(&loose), 0o700);

        // A symlink planted at the path: neither the link target dir nor file
        // gets its permissions changed.
        let victim_dir = dir.join("victim_dir");
        std::fs::create_dir(&victim_dir).unwrap();
        std::fs::set_permissions(&victim_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let victim_file = dir.join("victim_file");
        std::fs::write(&victim_file, "x").unwrap();
        std::fs::set_permissions(&victim_file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let link_dir = dir.join("link_dir");
        let link_file = dir.join("link_file");
        std::os::unix::fs::symlink(&victim_dir, &link_dir).unwrap();
        std::os::unix::fs::symlink(&victim_file, &link_file).unwrap();
        assert_eq!(tighten_owned_dir(&link_dir, uid), Ok(()));
        assert_eq!(tighten_owned_dir(&link_file, uid), Ok(()));
        assert_eq!(mode_of(&victim_dir), 0o755);
        assert_eq!(mode_of(&victim_file), 0o644);

        // A plain file at the path is left untouched.
        assert_eq!(tighten_owned_dir(&victim_file, uid), Ok(()));
        assert_eq!(mode_of(&victim_file), 0o644);

        // A dir owned by someone else (simulated uid) is not touched.
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(tighten_owned_dir(&loose, uid.wrapping_add(1)), Ok(()));
        assert_eq!(mode_of(&loose), 0o755);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn fallback_dir_works_under_0755_parent_from_umask_022() {
        fn set_mode(p: &Path, m: u32) {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        }
        fn mode_of(p: &Path) -> u32 {
            use std::os::unix::fs::PermissionsExt;
            std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777
        }
        let uid = current_uid().unwrap();
        let root = private_test_dir("fallback");
        // Downloader under umask 022: `$HOME/febeco` and `updates` are 0755.
        let febeco = root.join("febeco");
        let updates = febeco.join("updates");
        std::fs::create_dir_all(&updates).unwrap();
        set_mode(&febeco, 0o755);
        set_mode(&updates, 0o755);
        let got = prepare_private_subdir(&updates, uid).unwrap();
        assert_eq!(got, std::fs::canonicalize(&updates).unwrap());
        assert_eq!(mode_of(&updates), 0o700, "updates is tightened");
        assert_eq!(mode_of(&febeco), 0o755, "parent is left alone");

        // Fresh install: `updates` does not exist yet and is created 0o700.
        std::fs::remove_dir(&updates).unwrap();
        prepare_private_subdir(&updates, uid).unwrap();
        assert_eq!(mode_of(&updates), 0o700);

        // A parent writable by others is still rejected (no sticky exemption),
        // and `updates` is not touched.
        set_mode(&updates, 0o755);
        for bad in [0o775, 0o757, 0o1777] {
            set_mode(&febeco, bad);
            assert!(prepare_private_subdir(&updates, uid).is_err(), "{bad:o}");
            assert_eq!(mode_of(&updates), 0o755);
        }
        // A parent owned by someone else (simulated uid) is rejected. Root-owned
        // dirs are trusted by design, so this only holds when not running as root
        // (CI containers run as root).
        set_mode(&febeco, 0o755);
        if uid != 0 {
            assert!(verify_unreplaceable_dir(&febeco, uid.wrapping_add(1)).is_err());
        }

        // `updates` planted as a symlink to another dir: never tightened/used.
        let victim = root.join("victim");
        std::fs::create_dir(&victim).unwrap();
        set_mode(&victim, 0o755);
        std::fs::remove_dir(&updates).unwrap();
        std::os::unix::fs::symlink(&victim, &updates).unwrap();
        assert!(prepare_private_subdir(&updates, uid).is_err());
        assert_eq!(mode_of(&victim), 0o755);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn helper_runs_from_its_open_handle_not_the_path() {
        // Mirrors spawn_linux_apply_helper: bash reads the script via stdin
        // (the handle we created), so swapping the path afterwards is harmless.
        let dir = private_test_dir("fdrun");
        let marker = dir.join("marker");
        let script = format!(
            "exec </dev/null\necho ran > {}\nrm -f -- \"$1\"\n",
            shell_quote(&marker.to_string_lossy())
        );
        let (path, file) = create_helper_script(&dir, &script).unwrap();
        // Attacker-style swap: replace the path with a different script.
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, "echo hijacked > /dev/null\n").unwrap();
        let status = std::process::Command::new("bash")
            .arg("/dev/stdin")
            .arg(&path)
            .stdin(Stdio::from(file))
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "ran\n");
        assert!(!path.exists(), "helper removes the path it was given");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn helper_mode_is_forced_to_0700_even_if_umask_strips_owner_bits() {
        // Simulates a hostile umask (e.g. 0o477/0o777) by creating with a mode
        // that has no owner bits; the handle must still end up 0o700 so that
        // `bash /dev/stdin` can reopen it and actually run the script.
        use std::os::unix::fs::PermissionsExt;
        let dir = private_test_dir("umask");
        let marker = dir.join("marker");
        let script = format!(
            "exec </dev/null\necho ran > {}\nrm -f -- \"$1\"\n",
            shell_quote(&marker.to_string_lossy())
        );
        for create_mode in [0o000, 0o200, 0o300] {
            let names = [format!("h-{create_mode:o}.sh")];
            let (path, file) =
                create_helper_script_with_mode(&dir, &script, names, create_mode).unwrap();
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777;
            assert_eq!(mode, 0o700, "create_mode {create_mode:o}");
            let status = std::process::Command::new("bash")
                .arg("/dev/stdin")
                .arg(&path)
                .stdin(Stdio::from(file))
                .status()
                .unwrap();
            assert!(status.success(), "create_mode {create_mode:o}");
            assert_eq!(std::fs::read_to_string(&marker).unwrap(), "ran\n");
            assert!(!path.exists());
            std::fs::remove_file(&marker).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
