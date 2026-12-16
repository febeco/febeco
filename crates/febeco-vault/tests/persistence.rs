//! Integration tests: atomic on-disk persistence of the Context Vault.

use std::fs;
use std::path::PathBuf;

use febeco_contracts::ExpertKind;
use febeco_vault::{
    ContextSession, EpisodeQuery, NewEpisode, PilotMode, PrivacyTier, RetentionPolicy, Vault,
    VaultError, VAULT_SCHEMA_VERSION,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("febeco-vault-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn session(id: &str) -> ContextSession {
    ContextSession {
        session_id: id.into(),
        started_at: "2026-12-15T08:00:00Z".into(),
        ended_at: None,
        pilot_mode: PilotMode::BackgroundAgent,
        expert_kind: ExpertKind::AgentTurbo,
        primary_category: "expense".into(),
        active_tab_count: 1,
        privacy_tier: PrivacyTier::LocalRaw,
    }
}

#[test]
fn survives_reopen_and_never_writes_raw_pii() {
    let tmp = TempDir::new("reopen");
    let path = tmp.0.join("nested").join("vault.json");
    {
        let mut v = Vault::open(&path).unwrap();
        assert!(!path.exists(), "created lazily on first write");
        v.start_session(session("s1")).unwrap();
        v.record_episode(NewEpisode {
            session_id: Some("s1".into()),
            title: "Reset password for kim@example.com".into(),
            content: "temporary password: Hunter2!! and otp=123456".into(),
            tags: vec!["account".into()],
            ..Default::default()
        })
        .unwrap();
        v.end_session("s1", Some("2026-12-15T09:00:00Z")).unwrap();
    }
    let raw = fs::read_to_string(&path).unwrap();
    for leaked in ["kim@example.com", "Hunter2", "123456"] {
        assert!(!raw.contains(leaked), "{leaked} written to disk: {raw}");
    }
    let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "temp files left behind");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "vault file must be owner-only");
    }

    let reopened = Vault::open(&path).unwrap();
    assert_eq!(reopened.stats().episodes, 1);
    assert_eq!(
        reopened.session("s1").unwrap().ended_at.as_deref(),
        Some("2026-12-15T09:00:00Z")
    );
    let hits = reopened.search_episodes(&EpisodeQuery {
        text: Some("password".into()),
        ..Default::default()
    });
    assert_eq!(hits.len(), 1);
    assert_eq!(
        hits[0].episode.content,
        "temporary password: [REDACTED] and otp=[REDACTED]"
    );

    // Episode ids keep increasing across reopen.
    let mut reopened = reopened;
    let ep = reopened
        .record_episode(NewEpisode {
            title: "second".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(ep.episode_id, "ep_00000002");
    assert!(reopened.stats().persistent);
}

#[test]
fn rejects_corrupt_and_future_files() {
    let tmp = TempDir::new("corrupt");
    let bad = tmp.0.join("bad.json");
    fs::write(&bad, b"{not json").unwrap();
    assert!(matches!(Vault::open(&bad), Err(VaultError::Corrupt(_))));

    let future = tmp.0.join("future.json");
    fs::write(
        &future,
        format!("{{\"schema_version\": {}}}", VAULT_SCHEMA_VERSION + 1),
    )
    .unwrap();
    assert!(matches!(
        Vault::open(&future),
        Err(VaultError::UnsupportedSchema { .. })
    ));

    // A minimal older/partial document loads with defaults.
    let minimal = tmp.0.join("minimal.json");
    fs::write(&minimal, b"{\"schema_version\": 1}").unwrap();
    assert_eq!(Vault::open(&minimal).unwrap().stats().episodes, 0);
}

#[test]
fn retention_is_persisted() {
    let tmp = TempDir::new("retention");
    let path = tmp.0.join("vault.json");
    let mut v = Vault::open(&path).unwrap();
    v.start_session(session("s1")).unwrap();
    for i in 0..5 {
        v.record_episode(NewEpisode {
            title: format!("note {i}"),
            recorded_at: Some(format!("2026-12-1{i}T00:00:00Z")),
            privacy_tier: Some(PrivacyTier::LocalDerived),
            ..Default::default()
        })
        .unwrap();
    }
    let policy = RetentionPolicy {
        local_raw_ttl_days: None,
        max_episodes: Some(2),
        ..RetentionPolicy::default()
    };
    let report = v.apply_retention(&policy).unwrap();
    assert_eq!(report.episodes, 3);

    let reopened = Vault::open(&path).unwrap();
    let titles: Vec<_> = reopened
        .data()
        .episodes
        .iter()
        .map(|e| e.title.clone())
        .collect();
    assert_eq!(titles, ["note 3", "note 4"]);
}

#[test]
fn in_memory_vault_never_touches_disk() {
    let mut v = Vault::in_memory();
    v.start_session(session("s1")).unwrap();
    assert!(v.path().is_none());
    assert!(!v.stats().persistent);
    v.save().unwrap();
}
