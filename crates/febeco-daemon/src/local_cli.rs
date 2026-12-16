//! Browser-free CLI commands: Action Firewall checks and Context Vault status.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use febeco_contracts::{DiscardReport, FebecoError, FebecoResult, LaunchConfig, MemoryGuardStats};
use febeco_launcher::{plan_pool_slots, recommended_pool_size, PoolSlotPlan, WarmPoolConfig};
use febeco_safety::{ActionContext, ActionFirewall, FirewallVerdict, RiskLevel};
use febeco_vault::{Vault, VaultError, VAULT_SCHEMA_VERSION};
use serde::Serialize;
use serde_json::{json, Value};

use crate::memory_guard::{LinuxMemorySnapshot, MemoryGuardPolicy};

/// Environment variable overriding the Context Vault file.
pub const VAULT_PATH_ENV: &str = "FEBECO_VAULT_PATH";

const VAULT_FILE: &str = "context_vault.json";

/// Default vault file for `os`:
/// Windows `%LOCALAPPDATA%\Febeco\context_vault.json`, elsewhere
/// `$HOME/.local/share/febeco/context_vault.json`.
pub fn default_vault_path(os: &str, env: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    let dir = |key: &str| env(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    if os == "windows" {
        let base = dir("LOCALAPPDATA")
            .or_else(|| dir("USERPROFILE").map(|p| p.join("AppData").join("Local")))
            .unwrap_or_else(std::env::temp_dir);
        base.join("Febeco").join(VAULT_FILE)
    } else {
        let base = dir("HOME").unwrap_or_else(std::env::temp_dir);
        base.join(".local")
            .join("share")
            .join("febeco")
            .join(VAULT_FILE)
    }
}

/// `--vault-path` > `FEBECO_VAULT_PATH` > platform default.
pub fn resolve_vault_path(
    cli: Option<PathBuf>,
    os: &str,
    env: impl Fn(&str) -> Option<OsString>,
) -> PathBuf {
    cli.filter(|p| !p.as_os_str().is_empty())
        .or_else(|| {
            env(VAULT_PATH_ENV)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| default_vault_path(os, env))
}

/// Resolves the vault path from the real process environment.
pub fn vault_path_from_env(cli: Option<PathBuf>) -> PathBuf {
    resolve_vault_path(cli, std::env::consts::OS, |k| std::env::var_os(k))
}

/// Opens the persistent vault. The file is only created on the first write.
pub fn open_vault(path: &Path) -> FebecoResult<Vault> {
    Vault::open(path).map_err(|e| vault_error(path, e))
}

fn vault_error(path: &Path, e: VaultError) -> FebecoError {
    FebecoError::Internal(format!("context vault {}: {e}", path.display()))
}

/// Firewall decision token for scripts and the extension badge.
pub fn decision_token(level: RiskLevel) -> &'static str {
    match level {
        RiskLevel::Safe => "safe",
        RiskLevel::RequireApproval => "require_approval",
        RiskLevel::Block => "blocked",
    }
}

/// Inputs of `febeco safety-check`.
#[derive(Debug, Clone, Default)]
pub struct SafetyCheckArgs {
    pub url: String,
    pub action: String,
    pub label: Option<String>,
    pub text: Option<String>,
    pub field_type: Option<String>,
}

/// Classifies the action and returns masked JSON only: the raw text, label and URL are
/// never echoed.
pub fn safety_check(firewall: &ActionFirewall, args: SafetyCheckArgs) -> Value {
    let ctx = ActionContext {
        url: Some(args.url),
        action: Some(args.action),
        target: args.label,
        text: args.text,
        field_type: args.field_type,
    };
    verdict_json(&firewall.classify(&ctx))
}

fn verdict_json(verdict: &FirewallVerdict) -> Value {
    let reasons: Vec<&str> = verdict
        .findings
        .iter()
        .filter(|f| f.level > RiskLevel::Safe)
        .map(|f| f.reason.as_str())
        .collect();
    json!({
        "decision": decision_token(verdict.level),
        "allowed": verdict.is_safe(),
        "level": verdict.level,
        "categories": verdict.categories,
        "reasons": reasons,
        "summary": verdict.summary(),
        "host": verdict.host,
        "redacted_url": verdict.masked_url,
        "redacted_label": verdict.masked_target,
        "redacted_text": verdict.masked_text,
        "fingerprint": verdict.fingerprint,
        "firewall_decision": verdict.initial_decision(),
    })
}

/// Vault location and row counts. Counts only: no record content leaves the vault.
pub fn vault_status(path: &Path) -> FebecoResult<Value> {
    let exists = path.is_file();
    let vault = open_vault(path)?;
    let data = vault.data();
    let stats = vault.stats();
    let events = stats.delegation_events + stats.taste_transitions + stats.attention_signals;
    Ok(json!({
        "ok": true,
        "vault_path": path.display().to_string(),
        "exists": exists,
        "persistent": stats.persistent,
        "schema_version": if exists { data.schema_version } else { VAULT_SCHEMA_VERSION },
        "counts": {
            "events": events,
            "delegation_events": stats.delegation_events,
            "taste_transitions": stats.taste_transitions,
            "attention_signals": stats.attention_signals,
            "episodes": stats.episodes,
            "recipes": stats.tooling_recipes,
            "context_sessions": stats.context_sessions,
        },
        "pii": "none",
    }))
}

/// Recommended concurrency and pool tuning derived from logical CPU count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct HwTuning {
    pub logical_cpus: usize,
    pub recommended_pool_size: usize,
    pub recommended_encode_threads: usize,
}

/// Computes `febeco hw` tuning recommendations for a given logical CPU count.
pub fn hw_tuning_for_cpus(logical_cpus: usize) -> HwTuning {
    let logical_cpus = logical_cpus.max(1);
    let recommended_pool_size = recommended_pool_size(logical_cpus);
    let recommended_encode_threads = (logical_cpus / 2).clamp(1, 14);
    HwTuning {
        logical_cpus,
        recommended_pool_size,
        recommended_encode_threads,
    }
}

/// Computes [`HwTuning`] from the current host's logical CPU count.
pub fn hw_tuning() -> HwTuning {
    let logical_cpus = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1);
    hw_tuning_for_cpus(logical_cpus)
}

/// Returns the default warm Chrome pool size for this host.
pub fn default_pool_size() -> usize {
    let logical_cpus = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1);
    recommended_pool_size(logical_cpus)
}

/// Default lightweight offline URLs used by `febeco bench-pool`.
pub const DEFAULT_BENCH_POOL_URLS: &[&str] = &[
    "data:text/html,<h1>Febeco%20Pool%201</h1>",
    "data:text/html,<h1>Febeco%20Pool%202</h1>",
    "data:text/html,<h1>Febeco%20Pool%203</h1>",
    "data:text/html,<h1>Febeco%20Pool%204</h1>",
];

/// Parses repeated or comma-separated `--urls` arguments while keeping `data:`
/// URIs intact, falling back to [`DEFAULT_BENCH_POOL_URLS`] when empty.
pub fn parse_pool_urls(raw: &[String]) -> Vec<String> {
    let mut urls = Vec::new();
    for entry in raw {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("data:"))
        {
            urls.push(trimmed.to_string());
        } else {
            for part in trimmed.split(',') {
                let part = part.trim();
                if !part.is_empty() {
                    urls.push(part.to_string());
                }
            }
        }
    }
    if urls.is_empty() {
        DEFAULT_BENCH_POOL_URLS
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    } else {
        urls
    }
}

/// Serializable view of [`WarmPoolConfig`] for `febeco bench-pool` JSON output.
#[derive(Debug, Clone, Serialize)]
pub struct WarmPoolConfigSummary {
    pub size: usize,
    pub base_port: u16,
    pub base_profile_dir: PathBuf,
    pub base_launch: LaunchConfig,
}

impl From<&WarmPoolConfig> for WarmPoolConfigSummary {
    fn from(cfg: &WarmPoolConfig) -> Self {
        Self {
            size: cfg.size,
            base_port: cfg.base_port,
            base_profile_dir: cfg.base_profile_dir.clone(),
            base_launch: cfg.base_launch.clone(),
        }
    }
}

/// Serializable view of [`PoolSlotPlan`] for `febeco bench-pool` JSON output.
#[derive(Debug, Clone, Serialize)]
pub struct PoolSlotPlanSummary {
    pub index: usize,
    pub port: u16,
    pub profile_dir: PathBuf,
    pub config: LaunchConfig,
}

impl From<&PoolSlotPlan> for PoolSlotPlanSummary {
    fn from(plan: &PoolSlotPlan) -> Self {
        Self {
            index: plan.index,
            port: plan.port,
            profile_dir: plan.profile_dir.clone(),
            config: plan.config.clone(),
        }
    }
}

/// Validates a [`WarmPoolConfig`] and computes its planned slots.
pub fn validate_pool_plan(cfg: &WarmPoolConfig) -> FebecoResult<Vec<PoolSlotPlan>> {
    if cfg.size == 0 {
        return Err(FebecoError::LaunchFailed(
            "pool size must be non-zero".into(),
        ));
    }
    let plans = plan_pool_slots(cfg);
    if plans.len() != cfg.size {
        return Err(FebecoError::LaunchFailed(format!(
            "{} slots from port {} do not fit below port 65536",
            cfg.size, cfg.base_port
        )));
    }
    Ok(plans)
}

/// Structured JSON report emitted by `febeco memory-guard`.
#[derive(Debug, Clone, Serialize)]
pub struct MemoryGuardReport {
    pub platform: String,
    pub snapshot_before: LinuxMemorySnapshot,
    pub policy: MemoryGuardPolicy,
    pub should_discard: bool,
    pub trim_stats: MemoryGuardStats,
    pub discard_report: Option<DiscardReport>,
    pub snapshot_after: LinuxMemorySnapshot,
    pub saved_mb: f64,
}

/// Builds a [`MemoryGuardReport`] with non-negative `saved_mb`.
pub fn build_memory_guard_report(
    platform: &str,
    snapshot_before: LinuxMemorySnapshot,
    policy: MemoryGuardPolicy,
    should_discard: bool,
    trim_stats: MemoryGuardStats,
    discard_report: Option<DiscardReport>,
    snapshot_after: LinuxMemorySnapshot,
) -> MemoryGuardReport {
    let saved_mb = (snapshot_before.total_rss_mb - snapshot_after.total_rss_mb).max(0.0);
    MemoryGuardReport {
        platform: platform.to_string(),
        snapshot_before,
        policy,
        should_discard,
        trim_stats,
        discard_report,
        snapshot_after,
        saved_mb,
    }
}

/// Formats the additive `memory_guard` telemetry block for `febeco hw`.
pub fn hw_memory_guard_json(
    platform: &str,
    snapshot: LinuxMemorySnapshot,
    policy: &MemoryGuardPolicy,
) -> Value {
    json!({
        "platform": platform,
        "target_processes": snapshot.process_count,
        "total_rss_mb": snapshot.total_rss_mb,
        "idle_discard_threshold_mb": policy.idle_discard_threshold_mb,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use febeco_vault::{EpisodeKind, NewEpisode};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default();
            let dir = std::env::temp_dir().join(format!(
                "febeco-daemon-{tag}-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn env(key: &str) -> Option<OsString> {
        match key {
            "HOME" => Some("/home/u".into()),
            "LOCALAPPDATA" => Some(r"C:\Users\u\AppData\Local".into()),
            _ => None,
        }
    }

    fn slashes(p: &Path) -> String {
        p.to_string_lossy().replace('\\', "/")
    }

    #[test]
    fn default_vault_paths_per_platform() {
        assert_eq!(
            slashes(&default_vault_path("linux", env)),
            "/home/u/.local/share/febeco/context_vault.json"
        );
        assert_eq!(
            slashes(&default_vault_path("windows", env)),
            "C:/Users/u/AppData/Local/Febeco/context_vault.json"
        );
        // Without LOCALAPPDATA, Windows derives it from USERPROFILE.
        let win = default_vault_path("windows", |k| {
            (k == "USERPROFILE").then(|| OsString::from(r"C:\Users\u"))
        });
        assert_eq!(
            slashes(&win),
            "C:/Users/u/AppData/Local/Febeco/context_vault.json"
        );
        // Nothing set: falls back to the temp dir instead of panicking.
        assert!(default_vault_path("linux", |_| None).ends_with(VAULT_FILE));
    }

    #[test]
    fn vault_path_precedence_is_cli_then_env_then_default() {
        let with_env = |k: &str| match k {
            VAULT_PATH_ENV => Some(OsString::from("/env/vault.json")),
            other => env(other),
        };
        assert_eq!(
            resolve_vault_path(Some("/cli/v.json".into()), "linux", with_env),
            PathBuf::from("/cli/v.json")
        );
        assert_eq!(
            resolve_vault_path(None, "linux", with_env),
            PathBuf::from("/env/vault.json")
        );
        assert_eq!(
            resolve_vault_path(Some(PathBuf::new()), "linux", env),
            default_vault_path("linux", env)
        );
        let empty_env = |k: &str| (k == VAULT_PATH_ENV).then(OsString::new);
        assert!(resolve_vault_path(None, "linux", empty_env).ends_with(VAULT_FILE));
    }

    #[test]
    fn payment_requires_approval_and_masks_card_number() {
        let out = safety_check(
            &ActionFirewall::default(),
            SafetyCheckArgs {
                url: "https://shop.example.com/checkout?token=abc".into(),
                action: "click".into(),
                label: Some("Pay now".into()),
                text: Some("4111 1111 1111 1111".into()),
                field_type: None,
            },
        );
        assert_eq!(out["decision"], "require_approval");
        assert_eq!(out["allowed"], false);
        assert!(!out["reasons"].as_array().unwrap().is_empty());
        let raw = out.to_string();
        assert!(!raw.contains("4111 1111 1111 1111"), "{raw}");
        assert!(!raw.contains("4111111111111111"), "{raw}");
    }

    #[test]
    fn account_deletion_is_blocked_and_password_never_echoed() {
        let out = safety_check(
            &ActionFirewall::default(),
            SafetyCheckArgs {
                url: "https://example.com/settings".into(),
                action: "click".into(),
                label: Some("Delete account".into()),
                text: Some("hunter2-secret".into()),
                field_type: Some("password".into()),
            },
        );
        assert_eq!(out["decision"], "blocked");
        assert!(!out.to_string().contains("hunter2-secret"));
        assert!(out["redacted_text"].is_string());
    }

    #[test]
    fn plain_navigation_is_safe() {
        let out = safety_check(
            &ActionFirewall::default(),
            SafetyCheckArgs {
                url: "https://example.com/".into(),
                action: "navigate".into(),
                ..Default::default()
            },
        );
        assert_eq!(out["decision"], "safe");
        assert_eq!(out["allowed"], true);
        assert_eq!(out["reasons"], json!([]));
        assert_eq!(out["firewall_decision"], "auto_allowed");
    }

    #[test]
    fn vault_status_counts_without_content_and_does_not_create_file() {
        let tmp = TempDir::new("status");
        let path = tmp.0.join("nested").join(VAULT_FILE);
        let empty = vault_status(&path).unwrap();
        assert_eq!(empty["exists"], false);
        assert_eq!(empty["counts"]["episodes"], 0);
        assert!(!path.exists(), "status must not create the vault");

        let mut vault = open_vault(&path).unwrap();
        vault
            .record_episode(NewEpisode {
                kind: EpisodeKind::Note,
                title: "call alice@example.com".into(),
                content: "secret note 010-1234-5678".into(),
                ..Default::default()
            })
            .unwrap();
        let out = vault_status(&path).unwrap();
        assert_eq!(out["exists"], true);
        assert_eq!(out["counts"]["episodes"], 1);
        assert_eq!(out["counts"]["events"], 0);
        assert_eq!(out["pii"], "none");
        let raw = out.to_string();
        for leaked in ["alice", "secret note", "010-1234-5678"] {
            assert!(!raw.contains(leaked), "{leaked} leaked: {raw}");
        }
    }

    #[test]
    fn corrupt_vault_is_reported_not_overwritten() {
        let tmp = TempDir::new("corrupt");
        let path = tmp.0.join(VAULT_FILE);
        std::fs::write(&path, b"{not json").unwrap();
        let err = vault_status(&path).unwrap_err();
        assert!(err.to_string().contains("corrupt"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), b"{not json");
    }

    #[test]
    fn hw_tuning_recommendations_follow_cpu_tiers() {
        assert_eq!(
            hw_tuning_for_cpus(1),
            HwTuning {
                logical_cpus: 1,
                recommended_pool_size: 1,
                recommended_encode_threads: 1,
            }
        );
        assert_eq!(
            hw_tuning_for_cpus(4),
            HwTuning {
                logical_cpus: 4,
                recommended_pool_size: 1,
                recommended_encode_threads: 2,
            }
        );
        assert_eq!(
            hw_tuning_for_cpus(5),
            HwTuning {
                logical_cpus: 5,
                recommended_pool_size: 2,
                recommended_encode_threads: 2,
            }
        );
        assert_eq!(
            hw_tuning_for_cpus(32),
            HwTuning {
                logical_cpus: 32,
                recommended_pool_size: 2,
                recommended_encode_threads: 14,
            }
        );
        assert_eq!(
            hw_tuning_for_cpus(33),
            HwTuning {
                logical_cpus: 33,
                recommended_pool_size: 3,
                recommended_encode_threads: 14,
            }
        );
        assert_eq!(
            hw_tuning_for_cpus(64),
            HwTuning {
                logical_cpus: 64,
                recommended_pool_size: 3,
                recommended_encode_threads: 14,
            }
        );
    }

    #[test]
    fn hw_memory_guard_json_emits_expected_fields() {
        let out = hw_memory_guard_json(
            "linux",
            LinuxMemorySnapshot {
                process_count: 4,
                total_rss_mb: 512.5,
            },
            &MemoryGuardPolicy::default(),
        );
        assert_eq!(out["platform"], "linux");
        assert_eq!(out["target_processes"], 4);
        assert_eq!(out["total_rss_mb"], 512.5);
        assert_eq!(out["idle_discard_threshold_mb"], 1500.0);
    }

    #[test]
    fn parse_pool_urls_handles_defaults_commas_and_data_uris() {
        assert_eq!(parse_pool_urls(&[]).len(), 4);
        assert_eq!(
            parse_pool_urls(&["https://a.test, https://b.test".into()]),
            vec!["https://a.test", "https://b.test"]
        );
        assert_eq!(
            parse_pool_urls(&["data:text/html,<h1>One</h1>".into(), "about:blank".into(),]),
            vec!["data:text/html,<h1>One</h1>", "about:blank"]
        );
    }

    #[test]
    fn memory_guard_report_computes_non_negative_savings() {
        let report = build_memory_guard_report(
            "linux",
            LinuxMemorySnapshot {
                process_count: 3,
                total_rss_mb: 1600.0,
            },
            MemoryGuardPolicy::default(),
            true,
            MemoryGuardStats::default(),
            Some(DiscardReport {
                discarded_tabs: vec!["t2".into()],
                skipped_tabs: vec!["t1".into()],
            }),
            LinuxMemorySnapshot {
                process_count: 3,
                total_rss_mb: 1150.5,
            },
        );
        assert_eq!(report.platform, "linux");
        assert!(report.should_discard);
        assert!((report.saved_mb - 449.5).abs() < 1e-9);
        assert_eq!(report.discard_report.unwrap().discarded_tabs, vec!["t2"]);
    }
}
