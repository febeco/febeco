//! Local-first user settings, strictly opt-in anonymous telemetry, and
//! server-gated Pro license activation & plugin/rules synchronization.
//!
//! Security & Privacy guarantees:
//! - `telemetry_opt_in` defaults to `false`; nothing is sent unless explicitly enabled.
//! - Telemetry payloads contain ONLY app version, OS, GPU tier, mode, and numeric
//!   performance aggregates — never raw URLs, credentials, emails, or page text.
//! - `pro_license_key` is stored locally with `0600` permissions on Unix and is
//!   NEVER mirrored in plaintext into webpage globals or DOM attributes.

use std::path::PathBuf;
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

pub const DEFAULT_API_BASE_URL: &str = "https://febeco.app";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FebecoSettings {
    #[serde(default)]
    pub telemetry_opt_in: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pro_license_key: Option<String>,
    #[serde(default)]
    pub pro_active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pro_plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pro_expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pro_rules_version: Option<String>,
}

/// Safe public projection mirrored into browser UI (never contains raw license key).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PublicSettingsView {
    pub telemetry_opt_in: bool,
    pub pro_active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pro_plan: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pro_key_hint: Option<String>,
    pub pro_plugin_installed: bool,
    /// The native plugin passed its probe on this GPU and is in use.
    #[serde(default)]
    pub pro_plugin_loaded: bool,
    /// The native plugin targets this GPU (NVIDIA tiers only).
    #[serde(default)]
    pub pro_plugin_supported: bool,
    /// Pro GPU launch flags apply: an active license on a GPU (non-CPU) tier.
    #[serde(default)]
    pub pro_gpu_active: bool,
    #[serde(default)]
    pub gpu_name: String,
    #[serde(default)]
    pub gpu_tier: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pro_rules_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// What Pro GPU acceleration means on this machine, for the settings page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProGpuStatus {
    pub plugin_loaded: bool,
    pub plugin_supported: bool,
    pub gpu_active: bool,
    pub gpu_name: String,
    pub gpu_tier: String,
}

impl ProGpuStatus {
    pub fn evaluate(
        pro_active: bool,
        hw: &febeco_contracts::HardwareProfile,
        plugin_dir: &std::path::Path,
    ) -> Self {
        use febeco_contracts::GpuTier;
        let plugin_supported = matches!(
            hw.tier,
            GpuTier::NvidiaCudaInt4 | GpuTier::NvidiaAdaFp8 | GpuTier::NvidiaBlackwellFp4
        );
        let plugin_loaded = pro_active
            && plugin_dir.join(febeco_accel::PLUGIN_FILE_NAME).is_file()
            && febeco_accel::resolve_accel(true, plugin_dir, hw).loaded;
        let gpu_tier = serde_json::to_value(hw.tier)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        Self {
            plugin_loaded,
            plugin_supported,
            gpu_active: pro_active && hw.tier != GpuTier::CpuOnly,
            gpu_name: hw.gpu_name.clone(),
            gpu_tier,
        }
    }
}

pub fn settings_path() -> PathBuf {
    crate::febeco_data_dir().join("settings.json")
}

pub fn pro_rules_path() -> PathBuf {
    crate::febeco_data_dir().join("pro-rules.json")
}

pub fn api_base_url() -> String {
    std::env::var("FEBECO_API_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_API_BASE_URL.to_owned())
}

pub fn mask_license_key(key: &str) -> String {
    let trimmed = key.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "••••".to_owned();
    }
    let prefix: String = chars.iter().take(4).collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}••••{suffix}")
}

impl FebecoSettings {
    pub fn load() -> Self {
        let path = settings_path();
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = settings_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&path, json).map_err(|e| format!("write settings failed: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn public_view(&self, message: Option<String>) -> PublicSettingsView {
        let plugin_dir = crate::febeco_data_dir().join("plugins");
        let gpu =
            ProGpuStatus::evaluate(self.pro_active, &febeco_hw::probe_hardware(), &plugin_dir);
        self.public_view_with(
            message,
            &gpu,
            plugin_dir.join(febeco_accel::PLUGIN_FILE_NAME).is_file(),
        )
    }

    pub fn public_view_with(
        &self,
        message: Option<String>,
        gpu: &ProGpuStatus,
        plugin_installed: bool,
    ) -> PublicSettingsView {
        PublicSettingsView {
            telemetry_opt_in: self.telemetry_opt_in,
            pro_active: self.pro_active,
            pro_plan: self.pro_plan.clone(),
            pro_key_hint: self.pro_license_key.as_deref().map(mask_license_key),
            pro_plugin_installed: plugin_installed,
            pro_plugin_loaded: gpu.plugin_loaded,
            pro_plugin_supported: gpu.plugin_supported,
            pro_gpu_active: gpu.gpu_active,
            gpu_name: gpu.gpu_name.clone(),
            gpu_tier: gpu.gpu_tier.clone(),
            pro_rules_version: self.pro_rules_version.clone(),
            message,
        }
    }
}

impl PublicSettingsView {
    pub fn to_window_js(&self) -> String {
        let json = serde_json::to_string(self).unwrap_or_else(|_| "{}".to_owned());
        let attr_escaped = serde_json::to_string(&json).unwrap_or_else(|_| "\"{}\"".to_owned());
        format!(
            "window.__FEBECO_SETTINGS__ = {json}; if (document.documentElement) document.documentElement.setAttribute('data-febeco-settings', {attr_escaped});"
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsRequest {
    SetTelemetry(bool),
    ActivatePro(String),
    ClearPro,
}

pub fn parse_settings_request(raw: &str) -> Option<SettingsRequest> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    let action = val.get("action")?.as_str()?;
    match action {
        "telemetry" => Some(SettingsRequest::SetTelemetry(
            val.get("enabled")?.as_bool()?,
        )),
        "activate_pro" => {
            let key = val.get("key")?.as_str()?.trim();
            if key.len() >= 12 && key.len() <= 128 {
                Some(SettingsRequest::ActivatePro(key.to_owned()))
            } else {
                None
            }
        }
        "clear_pro" => Some(SettingsRequest::ClearPro),
        _ => None,
    }
}

fn curl_bin() -> &'static str {
    if cfg!(windows) {
        "curl.exe"
    } else {
        "curl"
    }
}

async fn curl_json_get(url: &str, bearer: Option<&str>) -> Result<(u16, String), String> {
    let mut cmd = Command::new(curl_bin());
    cmd.args([
        "-sS",
        "--max-time",
        "12",
        "-w",
        "\n%{http_code}",
        "-H",
        "Accept: application/json",
        "-H",
        &format!("User-Agent: FebecoBrowser/{}", env!("CARGO_PKG_VERSION")),
    ]);
    if let Some(tok) = bearer {
        cmd.args(["-H", &format!("Authorization: Bearer {tok}")]);
    }
    cmd.arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let out = cmd
        .output()
        .await
        .map_err(|e| format!("curl launch failed: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let (body, code_str) = stdout.rsplit_once('\n').unwrap_or(("", stdout.trim()));
    let code = code_str.trim().parse::<u16>().unwrap_or(0);
    if code == 0 {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("서버 연결 실패: {}", err.trim()));
    }
    Ok((code, body.to_owned()))
}

async fn curl_download_with_bearer(
    url: &str,
    bearer: &str,
    dest: &std::path::Path,
) -> Result<bool, String> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("mkdir failed: {e}"))?;
    }
    let part = dest.with_extension("part");
    let _ = tokio::fs::remove_file(&part).await;

    let mut cmd = Command::new(curl_bin());
    cmd.args([
        "-sS",
        "--max-time",
        "60",
        "-w",
        "%{http_code}",
        "-H",
        &format!("Authorization: Bearer {bearer}"),
        "-H",
        &format!("User-Agent: FebecoBrowser/{}", env!("CARGO_PKG_VERSION")),
        "-o",
    ])
    .arg(&part)
    .arg(url)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let out = cmd
        .output()
        .await
        .map_err(|e| format!("curl plugin download failed: {e}"))?;
    let code = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u16>()
        .unwrap_or(0);
    if code != 200 {
        let _ = tokio::fs::remove_file(&part).await;
        return Ok(false);
    }
    tokio::fs::rename(&part, dest)
        .await
        .map_err(|e| format!("rename plugin failed: {e}"))?;
    Ok(true)
}

#[derive(Debug, Deserialize)]
struct EntitlementResponse {
    ok: bool,
    plan: Option<String>,
    expires_at: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProRulesHeader {
    ok: bool,
    version: Option<String>,
}

/// Verifies `license_key` against `<api_base>/api/v1/pro/entitlement`, saves
/// entitlement state, and synchronizes Pro curated rules + closed-source GPU plugin.
pub async fn activate_and_sync_pro(
    settings: &mut FebecoSettings,
    license_key: &str,
) -> Result<PublicSettingsView, String> {
    let key = license_key.trim();
    if key.len() < 12 || key.len() > 128 {
        return Err("라이선스 키 형식이 올바르지 않습니다.".to_owned());
    }
    let base = api_base_url();
    let (status, body) =
        curl_json_get(&format!("{base}/api/v1/pro/entitlement"), Some(key)).await?;
    let parsed: EntitlementResponse = serde_json::from_str(&body).unwrap_or(EntitlementResponse {
        ok: false,
        plan: None,
        expires_at: None,
        error: Some(format!("HTTP {status}")),
    });
    if status != 200 || !parsed.ok {
        return Err(parsed
            .error
            .unwrap_or_else(|| format!("Pro 인증 실패 (HTTP {status})")));
    }

    settings.pro_license_key = Some(key.to_owned());
    settings.pro_active = true;
    settings.pro_plan = parsed.plan.or_else(|| Some("pro".to_owned()));
    settings.pro_expires_at = parsed.expires_at;

    // Best-effort sync of curated Pro rules
    if let Ok((200, rules_body)) =
        curl_json_get(&format!("{base}/api/v1/pro/rules"), Some(key)).await
    {
        if let Ok(hdr) = serde_json::from_str::<ProRulesHeader>(&rules_body) {
            if hdr.ok {
                let path = pro_rules_path();
                if let Some(p) = path.parent() {
                    let _ = tokio::fs::create_dir_all(p).await;
                }
                let _ = tokio::fs::write(&path, &rules_body).await;
                settings.pro_rules_version = hdr.version;
            }
        }
    }

    // Best-effort sync of closed-source Pro GPU native plugin
    let platform_os = if cfg!(windows) { "windows" } else { "linux" };
    let plugin_dest = crate::febeco_data_dir()
        .join("plugins")
        .join(febeco_accel::PLUGIN_FILE_NAME);
    let _ = curl_download_with_bearer(
        &format!("{base}/api/v1/pro/plugin/{platform_os}/x64"),
        key,
        &plugin_dest,
    )
    .await;

    settings.save()?;
    Ok(settings.public_view(Some("Pro 라이선스가 활성화되었습니다".to_owned())))
}

/// Sends a strictly anonymized opt-in performance heartbeat ONLY when
/// `settings.telemetry_opt_in == true`. Returns `Ok(true)` if accepted, `Ok(false)` if opted out.
pub async fn send_opt_in_telemetry(
    settings: &FebecoSettings,
    mode: &str,
    metrics: serde_json::Value,
) -> Result<bool, String> {
    if !settings.telemetry_opt_in {
        return Ok(false);
    }
    let hw = febeco_hw::probe_hardware();
    let payload = serde_json::json!({
        "opt_in": true,
        "app_version": env!("CARGO_PKG_VERSION"),
        "os": if cfg!(windows) { "windows" } else if cfg!(target_os = "macos") { "macos" } else { "linux" },
        "gpu_tier": format!("{:?}", hw.tier).to_ascii_lowercase(),
        "mode": mode,
        "metrics": metrics,
        "recipes": [],
    });
    let body_str = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    let base = api_base_url();
    let mut cmd = Command::new(curl_bin());
    cmd.args([
        "-sS",
        "--max-time",
        "10",
        "-w",
        "%{http_code}",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "-H",
        &format!("User-Agent: FebecoBrowser/{}", env!("CARGO_PKG_VERSION")),
        "-d",
        &body_str,
        "-o",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
        &format!("{base}/api/v1/telemetry/opt-in"),
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let out = cmd
        .output()
        .await
        .map_err(|e| format!("telemetry curl failed: {e}"))?;
    let code = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u16>()
        .unwrap_or(0);
    Ok(code == 200 || code == 202)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_opt_out_of_telemetry_and_mask_keys() {
        let s = FebecoSettings::default();
        assert!(!s.telemetry_opt_in);
        assert!(!s.pro_active);
        assert_eq!(mask_license_key("FBC-PRO-TEST-ACTIVE-9999"), "FBC-••••9999");
        assert_eq!(mask_license_key("short"), "••••");
    }

    #[test]
    fn public_view_never_exposes_raw_license_key() {
        let s = FebecoSettings {
            telemetry_opt_in: true,
            pro_license_key: Some("FBC-SUPER-SECRET-LICENSE-7777".to_owned()),
            pro_active: true,
            pro_plan: Some("pro_monthly".to_owned()),
            pro_expires_at: None,
            pro_rules_version: Some("2026.12.15-pro-v1".to_owned()),
        };
        let js = s.public_view(None).to_window_js();
        assert!(!js.contains("SUPER-SECRET"));
        assert!(js.contains("FBC-••••7777"));
        assert!(js.contains("\"pro_active\":true"));
    }

    #[test]
    fn amd_gpu_reports_pro_gpu_active_without_native_plugin() {
        let hw = febeco_contracts::HardwareProfile {
            gpu_name: "AMD Radeon 780M Graphics".to_owned(),
            tier: febeco_contracts::GpuTier::GenericGpuVulkan,
            ..Default::default()
        };
        let dir = std::env::temp_dir().join("febeco-no-plugins-here");
        let gpu = ProGpuStatus::evaluate(true, &hw, &dir);
        assert!(gpu.gpu_active);
        assert!(!gpu.plugin_supported);
        assert!(!gpu.plugin_loaded);
        assert_eq!(gpu.gpu_tier, "generic_gpu_vulkan");
        let free = ProGpuStatus::evaluate(false, &hw, &dir);
        assert!(!free.gpu_active);

        let nvidia = febeco_contracts::HardwareProfile {
            tier: febeco_contracts::GpuTier::NvidiaCudaInt4,
            ..Default::default()
        };
        assert!(ProGpuStatus::evaluate(true, &nvidia, &dir).plugin_supported);
        let cpu = febeco_contracts::HardwareProfile::default();
        assert!(!ProGpuStatus::evaluate(true, &cpu, &dir).gpu_active);
    }

    #[test]
    fn parses_settings_requests_safely() {
        assert_eq!(
            parse_settings_request(r#"{"action":"telemetry","enabled":true}"#),
            Some(SettingsRequest::SetTelemetry(true))
        );
        assert_eq!(
            parse_settings_request(r#"{"action":"activate_pro","key":"FBC-1234-5678-ABCD"}"#),
            Some(SettingsRequest::ActivatePro(
                "FBC-1234-5678-ABCD".to_owned()
            ))
        );
        assert_eq!(
            parse_settings_request(r#"{"action":"activate_pro","key":"too-short"}"#),
            None
        );
        assert_eq!(
            parse_settings_request(r#"{"action":"clear_pro"}"#),
            Some(SettingsRequest::ClearPro)
        );
    }
}
