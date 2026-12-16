//! Runs the real `febeco` binary for the browser-free subcommands.

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

fn febeco() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_febeco"));
    // Never touch the developer's real vault.
    cmd.env_remove("FEBECO_VAULT_PATH");
    cmd
}

fn run_json(cmd: &mut Command) -> Value {
    let out = cmd.output().expect("run febeco");
    assert!(
        out.status.success(),
        "status {:?}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("stdout is JSON")
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let dir =
            std::env::temp_dir().join(format!("febeco-cli-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn safety_check_requires_approval_for_password_and_masks_it() {
    let out = run_json(febeco().args([
        "safety-check",
        "--url",
        "https://accounts.example.com/login",
        "--action",
        "type",
        "--label",
        "Password",
        "--text",
        "correct-horse-battery",
    ]));
    assert_eq!(out["decision"], "require_approval");
    assert!(!out["reasons"].as_array().unwrap().is_empty());
    assert!(out["redacted_text"].is_string());
    let raw = out.to_string();
    assert!(!raw.contains("correct-horse-battery"), "{raw}");
}

#[test]
fn safety_check_blocks_javascript_urls() {
    let out = run_json(febeco().args([
        "safety-check",
        "--url",
        "javascript:alert(1)",
        "--action",
        "navigate",
    ]));
    assert_eq!(out["decision"], "blocked");
    assert_eq!(out["allowed"], false);
}

#[test]
fn safety_check_without_required_args_fails() {
    let out = febeco()
        .args(["safety-check", "--action", "click"])
        .output()
        .unwrap();
    assert!(!out.status.success());
}

#[test]
fn vault_status_reads_cli_path_then_env_path() {
    let tmp = TempDir::new("vault");
    let cli_path = tmp.0.join("cli").join("context_vault.json");
    let out = run_json(
        febeco()
            .args(["vault-status", "--vault-path"])
            .arg(&cli_path),
    );
    assert_eq!(out["ok"], true);
    assert_eq!(out["exists"], false);
    assert_eq!(out["counts"]["events"], 0);
    assert_eq!(out["counts"]["episodes"], 0);
    assert_eq!(out["counts"]["recipes"], 0);
    assert_eq!(out["pii"], "none");
    assert_eq!(PathBuf::from(out["vault_path"].as_str().unwrap()), cli_path);
    assert!(!cli_path.exists(), "vault-status must not create the vault");

    let env_path = tmp.0.join("env.json");
    let out = run_json(
        febeco()
            .arg("vault-status")
            .env("FEBECO_VAULT_PATH", &env_path),
    );
    assert_eq!(PathBuf::from(out["vault_path"].as_str().unwrap()), env_path);
}

#[test]
fn vault_status_rejects_corrupt_vault() {
    let tmp = TempDir::new("corrupt");
    let path = tmp.0.join("context_vault.json");
    std::fs::write(&path, "garbage").unwrap();
    let out = febeco()
        .args(["vault-status", "--vault-path"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("context vault"));
    assert!(out.stdout.is_empty());
}

#[test]
fn mcp_refuses_corrupt_vault_before_touching_a_browser() {
    let tmp = TempDir::new("mcp");
    let path = tmp.0.join("context_vault.json");
    std::fs::write(&path, "garbage").unwrap();
    // Port 1 is never a CDP endpoint; the vault error must come first anyway.
    let out = febeco()
        .args(["mcp", "--port", "1", "--vault-path"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("context vault"), "{stderr}");
    assert!(out.stdout.is_empty(), "MCP stdout must stay clean");
}

#[test]
fn hw_emits_hardware_accel_memory_guard_and_tuning_json() {
    let out = run_json(febeco().arg("hw"));
    assert!(out["hardware"].is_object(), "missing hardware: {out}");
    assert!(
        out["accel_plugin"].is_object(),
        "missing accel_plugin: {out}"
    );

    let mg = &out["memory_guard"];
    assert!(mg.is_object(), "missing memory_guard: {out}");
    assert_eq!(mg["platform"], std::env::consts::OS);
    assert!(
        mg["target_processes"].is_u64(),
        "bad target_processes: {mg}"
    );
    let rss = mg["total_rss_mb"].as_f64().expect("total_rss_mb is f64");
    assert!(rss.is_finite() && rss >= 0.0, "bad total_rss_mb: {rss}");
    assert_eq!(mg["idle_discard_threshold_mb"], 1500.0);

    let tuning = &out["tuning"];
    assert!(tuning.is_object(), "missing tuning: {out}");
    let cpus = tuning["logical_cpus"]
        .as_u64()
        .expect("logical_cpus is u64");
    assert!(cpus >= 1);
    let pool = tuning["recommended_pool_size"]
        .as_u64()
        .expect("recommended_pool_size is u64");
    assert!((1..=3).contains(&pool), "bad pool size: {pool}");
    let enc = tuning["recommended_encode_threads"]
        .as_u64()
        .expect("recommended_encode_threads is u64");
    assert!((1..=14).contains(&enc), "bad encode threads: {enc}");
}

#[test]
fn memory_guard_trim_only_prints_structured_json() {
    let out = run_json(febeco().args(["memory-guard", "--trim-only"]));
    assert_eq!(out["platform"], std::env::consts::OS);

    let before = &out["snapshot_before"];
    assert!(before.is_object(), "missing snapshot_before: {out}");
    assert!(before["process_count"].is_u64());
    let before_rss = before["total_rss_mb"].as_f64().expect("before rss");
    assert!(before_rss.is_finite() && before_rss >= 0.0);

    let policy = &out["policy"];
    assert!(policy.is_object(), "missing policy: {out}");
    assert_eq!(policy["idle_discard_threshold_mb"], 1500.0);
    assert_eq!(policy["min_idle_tabs"], 2);

    assert_eq!(out["should_discard"], false);
    assert!(out["discard_report"].is_null());

    let trim = &out["trim_stats"];
    assert!(trim.is_object(), "missing trim_stats: {out}");
    assert!(trim["processes_trimmed"].is_u64());
    assert!(trim["before_mb"].as_f64().is_some());
    assert!(trim["after_mb"].as_f64().is_some());

    let after = &out["snapshot_after"];
    assert!(after.is_object(), "missing snapshot_after: {out}");
    assert!(after["process_count"].is_u64());
    let saved = out["saved_mb"].as_f64().expect("saved_mb is f64");
    assert!(saved.is_finite() && saved >= 0.0);

    // Without --port, browser-free mode also succeeds and honors --threshold-mb.
    let no_port = run_json(febeco().args(["memory-guard", "--threshold-mb", "750"]));
    assert_eq!(no_port["policy"]["idle_discard_threshold_mb"], 750.0);
    assert_eq!(no_port["should_discard"], false);
    assert!(no_port["discard_report"].is_null());
}

#[test]
fn bench_pool_dry_run_plans_recommended_slots_with_distinct_ports_and_profiles() {
    let cpus = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1);
    let expected = febeco_launcher::recommended_pool_size(cpus);

    let out = run_json(febeco().args(["bench-pool", "--dry-run"]));
    assert_eq!(out["dry_run"], true);
    assert_eq!(out["recommended_pool_size"].as_u64(), Some(expected as u64));
    assert_eq!(out["pool_config"]["size"].as_u64(), Some(expected as u64));
    assert_eq!(out["pool_config"]["base_port"], 9440);
    assert_eq!(out["pool_config"]["base_launch"]["headless"], true);
    assert_eq!(out["pool_config"]["base_launch"]["pro_accel"], false);

    let slots = out["slots"].as_array().expect("slots array");
    assert_eq!(slots.len(), expected);

    let mut ports = HashSet::new();
    let mut profile_dirs = HashSet::new();
    for (idx, slot) in slots.iter().enumerate() {
        assert_eq!(slot["index"].as_u64(), Some(idx as u64));
        let port = slot["port"].as_u64().expect("slot port");
        assert_eq!(port, 9440 + idx as u64);
        assert!(ports.insert(port), "duplicate port {port}");

        let dir = slot["profile_dir"]
            .as_str()
            .expect("slot profile_dir")
            .to_string();
        assert!(
            dir.ends_with(&format!("slot-{idx}")),
            "unexpected profile dir: {dir}"
        );
        assert!(profile_dirs.insert(dir), "duplicate profile dir");
    }
    assert_eq!(ports.len(), expected);
    assert_eq!(profile_dirs.len(), expected);
    assert_eq!(out["urls"].as_array().expect("urls").len(), 4);

    // Explicit overrides and comma-separated URLs.
    let custom = run_json(febeco().args([
        "bench-pool",
        "--dry-run",
        "--pool-size",
        "3",
        "--base-port",
        "9550",
        "--headless=false",
        "--urls",
        "https://a.test,https://b.test",
    ]));
    let custom_slots = custom["slots"].as_array().expect("custom slots");
    assert_eq!(custom_slots.len(), 3);
    assert_eq!(custom_slots[0]["port"], 9550);
    assert_eq!(custom_slots[2]["port"], 9552);
    assert_eq!(custom["pool_config"]["base_launch"]["headless"], false);
    assert_eq!(custom["urls"].as_array().expect("custom urls").len(), 2);
}
