use std::collections::BTreeMap;

use febeco_contracts::ExpertKind;

use crate::time::parse_rfc3339_ms;
use crate::*;

fn session(id: &str, started_at: &str, tier: PrivacyTier) -> ContextSession {
    ContextSession {
        session_id: id.into(),
        started_at: started_at.into(),
        ended_at: None,
        pilot_mode: PilotMode::DualPilot,
        expert_kind: ExpertKind::Media,
        primary_category: "video_documentary".into(),
        active_tab_count: 3,
        privacy_tier: tier,
    }
}

fn signal(sid: &str, cat: &str, active: u64, passive: u64, media: u64) -> AttentionSignal {
    AttentionSignal {
        session_id: sid.into(),
        category: cat.into(),
        host_hash: "https://www.youtube.com/watch?v=1".into(),
        expert_kind: ExpertKind::Media,
        active_dwell_ms: active,
        passive_dwell_ms: passive,
        media_play_ms: media,
        scroll_depth_pct: 40.0,
        interaction_count: 3,
        interruption_count: 1,
        privacy_tier: PrivacyTier::LocalDerived,
        recorded_at: "2026-12-15T08:00:00Z".into(),
    }
}

fn recipe(id: &str) -> ToolingRecipe {
    let mut input_schema = BTreeMap::new();
    input_schema.insert("amount".into(), "number".into());
    ToolingRecipe {
        recipe_id: id.into(),
        name: "영수증 정산 for alice@corp.example.com".into(),
        description: "token=abc123 in body".into(),
        category: "expense".into(),
        target_host_pattern: "https://erp.example.com/form?session=xyz".into(),
        trigger_kind: RecipeTriggerKind::Manual,
        steps: vec![RecipeStep {
            action_kind: "type".into(),
            target_selector: "input#card".into(),
            param_key: Some("card".into()),
            literal_value: Some("4111 1111 1111 1111".into()),
            requires_approval: true,
        }],
        input_schema,
        requires_approval: true,
        privacy_tier: PrivacyTier::LocalDerived,
        run_count: 0,
        success_count: 0,
        avg_elapsed_ms: 0.0,
    }
}

fn delegation(sid: &str, recipe_id: Option<&str>, at: &str) -> DelegationEvent {
    DelegationEvent {
        session_id: sid.into(),
        recipe_id: recipe_id.map(str::to_string),
        task_category: "expense".into(),
        host_pattern: "https://erp.example.com/a?access_token=zzz".into(),
        status: DelegationStatus::Completed,
        firewall_decision: FirewallDecision::HumanApproved,
        steps_count: 4,
        elapsed_ms: 1200,
        saved_estimate_ms: 60_000,
        error_code: None,
        privacy_tier: PrivacyTier::LocalRaw,
        occurred_at: at.into(),
    }
}

fn vault_with_session() -> Vault {
    let mut v = Vault::in_memory();
    v.start_session(session("s1", "2026-12-15T08:00:00Z", PrivacyTier::LocalRaw))
        .unwrap();
    v
}

#[test]
fn foreign_keys_and_checks_are_enforced() {
    let mut v = vault_with_session();
    let err = v
        .record_attention(signal("missing", "video", 1, 1, 1))
        .unwrap_err();
    assert!(matches!(err, VaultError::Invalid(_)), "{err}");

    let mut bad = signal("s1", "video", 1, 1, 1);
    bad.scroll_depth_pct = 101.0;
    assert!(v.record_attention(bad).is_err());

    let mut bad_ts = signal("s1", "video", 1, 1, 1);
    bad_ts.recorded_at = "yesterday".into();
    assert!(v.record_attention(bad_ts).is_err());

    let err = v
        .record_delegation(delegation("s1", Some("nope"), "2026-12-15T08:00:00Z"))
        .unwrap_err();
    assert!(err.to_string().contains("tooling_recipes"));

    assert!(v
        .start_session(session(" ", "2026-12-15T08:00:00Z", PrivacyTier::LocalRaw))
        .is_err());
    assert!(matches!(
        v.end_session("nope", None),
        Err(VaultError::NotFound(_))
    ));
}

#[test]
fn hosts_are_hashed_and_text_scrubbed_on_write() {
    let mut v = vault_with_session();
    v.record_attention(signal("s1", "video", 1, 1, 1)).unwrap();
    let stored = &v.data().attention_signals[0];
    assert!(is_host_hash(&stored.host_hash), "{}", stored.host_hash);
    assert_eq!(stored.host_hash, host_hash("youtube.com"));
    assert_eq!(
        host_hash("https://user@WWW.YouTube.com:443/x"),
        host_hash("youtube.com")
    );
    assert_ne!(host_hash("youtube.com"), host_hash("naver.com"));

    v.record_transition(TasteTransition {
        session_id: "s1".into(),
        from_category: "news for bob@example.com".into(),
        to_category: "".into(),
        from_host_hash: host_hash("news.example.com"),
        to_host_hash: "video.example.com".into(),
        transition_kind: TransitionKind::OrganicClick,
        dwell_before_ms: 1000,
        privacy_tier: PrivacyTier::LocalDerived,
        occurred_at: "2026-12-15T08:01:00Z".into(),
    })
    .unwrap();
    let t = &v.transitions_for_session("s1")[0];
    assert_eq!(t.from_category, "news for [REDACTED_EMAIL]");
    assert_eq!(t.to_category, "general");
    assert_eq!(t.from_host_hash, host_hash("news.example.com"));
    assert!(is_host_hash(&t.to_host_hash));

    v.record_delegation(delegation("s1", None, "2026-12-15T08:02:00Z"))
        .unwrap();
    let d = &v.delegations_for_session("s1")[0];
    assert_eq!(
        d.host_pattern,
        "https://erp.example.com/a?access_token=[REDACTED]"
    );
}

#[test]
fn recipes_are_sanitized_and_track_runs() {
    let mut v = vault_with_session();
    let rec = v.upsert_recipe(recipe("r1")).unwrap().clone();
    assert_eq!(rec.recipe.name, "영수증 정산 for [REDACTED_EMAIL]");
    assert_eq!(rec.recipe.description, "token=[REDACTED] in body");
    assert_eq!(
        rec.recipe.target_host_pattern,
        "https://erp.example.com/form?session=[REDACTED]"
    );
    assert_eq!(
        rec.recipe.steps[0].literal_value.as_deref(),
        Some("[REDACTED_CARD]")
    );
    assert!(rec.last_run_at.is_none());

    v.record_recipe_run("r1", true, 1000).unwrap();
    v.record_recipe_run("r1", false, 2000).unwrap();
    let r = v.recipe("r1").unwrap();
    assert_eq!((r.recipe.run_count, r.recipe.success_count), (2, 1));
    assert_eq!(r.recipe.avg_elapsed_ms, 1500.0);
    assert!(r.last_run_at.is_some());

    let mut invalid = recipe("r2");
    invalid.success_count = 5;
    assert!(v.upsert_recipe(invalid).is_err());
    assert!(v.record_recipe_run("missing", true, 1).is_err());
}

#[test]
fn deleting_recipe_sets_delegation_recipe_null() {
    let mut v = vault_with_session();
    v.upsert_recipe(recipe("r1")).unwrap();
    v.record_delegation(delegation("s1", Some("r1"), "2026-12-15T08:00:00Z"))
        .unwrap();
    v.delete_recipe("r1").unwrap();
    assert_eq!(v.data().delegation_events.len(), 1);
    assert_eq!(v.data().delegation_events[0].recipe_id, None);
    assert!(v.delete_recipe("r1").is_err());
}

#[test]
fn deleting_session_cascades() {
    let mut v = vault_with_session();
    v.start_session(session("s2", "2026-12-15T09:00:00Z", PrivacyTier::LocalRaw))
        .unwrap();
    v.record_attention(signal("s1", "video", 1, 1, 1)).unwrap();
    v.record_attention(signal("s2", "video", 1, 1, 1)).unwrap();
    v.record_delegation(delegation("s1", None, "2026-12-15T08:00:00Z"))
        .unwrap();
    v.record_episode(NewEpisode {
        session_id: Some("s1".into()),
        title: "note".into(),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(v.delete_session("s1").unwrap(), 3);
    let s = v.stats();
    assert_eq!(
        (
            s.context_sessions,
            s.attention_signals,
            s.delegation_events,
            s.episodes
        ),
        (1, 1, 0, 0)
    );
}

#[test]
fn immersion_scores_match_sql_view_formula() {
    let mut v = vault_with_session();
    v.start_session(session("s2", "2026-12-15T09:00:00Z", PrivacyTier::LocalRaw))
        .unwrap();
    // active 900k / (900k + 100k) = 0.9; media 850k / 900k; scroll 40%; 1 interruption/signal.
    v.record_attention(signal("s1", "video", 600_000, 50_000, 550_000))
        .unwrap();
    v.record_attention(signal("s2", "video", 300_000, 50_000, 300_000))
        .unwrap();
    let mut zero = signal("s1", "article", 0, 0, 0);
    zero.scroll_depth_pct = 0.0;
    zero.interruption_count = 10;
    v.record_attention(zero).unwrap();

    let scores = v.category_immersion_scores();
    assert_eq!(scores.len(), 2);
    assert_eq!(scores[0].category, "article");
    assert_eq!(scores[0].immersion_score, 0.0, "clamped at 0");
    assert_eq!(scores[0].active_ratio, 0.0);

    let video = &scores[1];
    assert_eq!(video.session_count, 2);
    assert_eq!(video.signal_count, 2);
    assert_eq!(video.total_active_dwell_ms, 900_000);
    assert_eq!(video.active_ratio, 0.9);
    assert_eq!(video.avg_scroll_depth_pct, 40.0);
    let expected = 50.0 * 0.9 + 25.0 * (850_000.0 / 900_000.0) + 25.0 * 0.4 - 10.0;
    assert_eq!(
        video.immersion_score,
        (expected * 100.0_f64).round() / 100.0
    );
}

#[test]
fn episodes_are_scrubbed_and_searchable() {
    let mut v = vault_with_session();
    let ep = v
        .record_episode(NewEpisode {
            session_id: Some("s1".into()),
            kind: EpisodeKind::Observation,
            title: "Invoice from billing@vendor.example.com".into(),
            content: "Paid with 4111-1111-1111-1111, call 010-1234-5678. API key sk_live_abcdefgh12345678".into(),
            tags: vec!["Finance".into(), "invoice".into(), "finance".into()],
            url: Some("https://pay.vendor.example.com/inv?id=7&token=secret".into()),
            privacy_tier: None,
            recorded_at: Some("2026-12-14T10:00:00Z".into()),
        })
        .unwrap();
    assert_eq!(ep.episode_id, "ep_00000001");
    assert_eq!(ep.title, "Invoice from [REDACTED_EMAIL]");
    assert_eq!(
        ep.content,
        "Paid with [REDACTED_CARD], call [REDACTED_PHONE]. API key [REDACTED_TOKEN]"
    );
    assert_eq!(ep.tags, vec!["finance", "invoice"]);
    assert_eq!(
        ep.url.as_deref(),
        Some("https://pay.vendor.example.com/inv?id=7&token=[REDACTED]")
    );
    assert_eq!(ep.host.as_deref(), Some("pay.vendor.example.com"));
    assert_eq!(ep.privacy_tier, PrivacyTier::LocalRaw);
    for kind in [
        PiiKind::Email,
        PiiKind::CardNumber,
        PiiKind::Phone,
        PiiKind::ApiToken,
        PiiKind::SecretParam,
    ] {
        assert!(ep.redactions.contains(&kind), "{kind:?}");
    }

    v.record_episode(NewEpisode {
        title: "Watched rust async talk".into(),
        content: "tokio runtime internals, invoice unrelated".into(),
        tags: vec!["video".into()],
        url: Some("https://www.youtube.com/watch?v=abc".into()),
        privacy_tier: Some(PrivacyTier::LocalDerived),
        recorded_at: Some("2026-12-15T10:00:00Z".into()),
        ..Default::default()
    })
    .unwrap();
    v.record_episode(NewEpisode {
        title: "Grocery list".into(),
        recorded_at: Some("2026-12-13T10:00:00Z".into()),
        ..Default::default()
    })
    .unwrap();

    let hits = v.search_episodes(&EpisodeQuery {
        text: Some("invoice".into()),
        ..Default::default()
    });
    assert_eq!(hits.len(), 2);
    assert_eq!(
        hits[0].episode.episode_id, "ep_00000001",
        "title match ranks first"
    );
    assert!(hits[0].score > hits[1].score);

    let by_tag = v.search_episodes(&EpisodeQuery {
        tags: vec!["FINANCE".into()],
        ..Default::default()
    });
    assert_eq!(by_tag.len(), 1);

    let by_host = v.search_episodes(&EpisodeQuery {
        host: Some("youtube.com".into()),
        ..Default::default()
    });
    assert_eq!(by_host.len(), 1);
    assert_eq!(by_host[0].episode.title, "Watched rust async talk");

    let recent_first = v.search_episodes(&EpisodeQuery {
        since: Some("2026-12-14T00:00:00Z".into()),
        ..Default::default()
    });
    let ids: Vec<_> = recent_first
        .iter()
        .map(|h| h.episode.episode_id.as_str())
        .collect();
    assert_eq!(ids, ["ep_00000002", "ep_00000001"]);

    let derived_only = v.search_episodes(&EpisodeQuery {
        min_tier: Some(PrivacyTier::LocalDerived),
        ..Default::default()
    });
    assert_eq!(derived_only.len(), 1);

    let limited = v.search_episodes(&EpisodeQuery {
        limit: Some(1),
        ..Default::default()
    });
    assert_eq!(limited.len(), 1);

    assert!(v
        .search_episodes(&EpisodeQuery {
            text: Some("nonexistent".into()),
            ..Default::default()
        })
        .is_empty());
    assert!(v.episode("ep_00000003").is_some());
    v.delete_episode("ep_00000003").unwrap();
    assert!(v.episode("ep_00000003").is_none());
    assert!(v.delete_episode("ep_00000003").is_err());
}

#[test]
fn episode_validation() {
    let mut v = vault_with_session();
    assert!(v
        .record_episode(NewEpisode {
            title: "   ".into(),
            ..Default::default()
        })
        .is_err());
    assert!(v
        .record_episode(NewEpisode {
            title: "x".into(),
            session_id: Some("nope".into()),
            ..Default::default()
        })
        .is_err());
    assert!(v
        .record_episode(NewEpisode {
            title: "x".into(),
            tags: (0..40).map(|i| i.to_string()).collect(),
            ..Default::default()
        })
        .is_err());
}

#[test]
fn shareable_export_is_zero_pii_and_respects_min_runs() {
    let mut v = vault_with_session();
    v.upsert_recipe(recipe("r1")).unwrap();
    let mut used = recipe("r2");
    used.category = "travel".into();
    used.run_count = 5;
    used.success_count = 4;
    v.upsert_recipe(used).unwrap();

    let export = v.export_shareable(1);
    assert_eq!(export.patterns.len(), 1);
    assert_eq!(export.withheld, 1);
    assert_eq!(export.privacy_tier, PrivacyTier::AnonymizedShareable);
    let p = &export.patterns[0];
    assert_eq!(p.category, "travel");
    assert_eq!(p.generalized_host_pattern, "*.example.com");
    assert_eq!(p.success_rate, 0.8);

    let json = serde_json::to_string(&export).unwrap();
    for forbidden in ["alice", "r2", "erp.", "4111", "abc123", "xyz", "영수증"] {
        assert!(!json.contains(forbidden), "leaked {forbidden}: {json}");
    }
    assert!(!contains_sensitive(&json));

    let all = v.export_shareable(0);
    assert_eq!(all.patterns.len(), 2);
}

#[test]
fn retention_expires_by_tier_and_caps() {
    let now = parse_rfc3339_ms("2026-12-15T00:00:00Z").unwrap();
    let mut v = Vault::in_memory();
    // Old raw session (expires, cascades) and a fresh one.
    v.start_session(session(
        "old",
        "2026-10-01T00:00:00Z",
        PrivacyTier::LocalRaw,
    ))
    .unwrap();
    v.start_session(session(
        "new",
        "2026-12-14T00:00:00Z",
        PrivacyTier::LocalRaw,
    ))
    .unwrap();
    v.record_delegation(delegation("old", None, "2026-10-01T00:00:00Z"))
        .unwrap();
    // Old derived signal on the fresh session survives (365d TTL).
    let mut s = signal("new", "video", 1, 1, 1);
    s.recorded_at = "2026-06-01T00:00:00Z".into();
    v.record_attention(s).unwrap();
    // Raw episodes: one expired, three fresh.
    for (i, ts) in [
        "2026-11-01T00:00:00Z",
        "2026-12-10T00:00:00Z",
        "2026-12-11T00:00:00Z",
        "2026-12-12T00:00:00Z",
    ]
    .iter()
    .enumerate()
    {
        v.record_episode(NewEpisode {
            title: format!("e{i}"),
            recorded_at: Some(ts.to_string()),
            ..Default::default()
        })
        .unwrap();
    }
    // Anonymized episode is kept forever by default.
    v.record_episode(NewEpisode {
        title: "shareable".into(),
        privacy_tier: Some(PrivacyTier::AnonymizedShareable),
        recorded_at: Some("2020-01-01T00:00:00Z".into()),
        ..Default::default()
    })
    .unwrap();

    let policy = RetentionPolicy {
        max_episodes: Some(3),
        ..RetentionPolicy::default()
    };
    let report = v.apply_retention_at(&policy, now).unwrap();
    assert_eq!(report.context_sessions, 1);
    assert_eq!(report.cascaded, 1, "delegation of the old session");
    assert_eq!(report.attention_signals, 0);
    assert_eq!(report.episodes, 2, "one by TTL, one by cap");
    assert_eq!(report.evaluated_at, "2026-12-15T00:00:00.000Z");
    assert!(v.session("old").is_none() && v.session("new").is_some());
    let titles: Vec<_> = v.data().episodes.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(
        titles,
        ["e1", "e2", "e3"],
        "cap drops the oldest row of any tier"
    );

    let again = v.apply_retention_at(&policy, now).unwrap();
    assert!(again.is_empty());
    let none = v
        .apply_retention_at(&RetentionPolicy::keep_all(), now + 10_000 * 86_400_000)
        .unwrap();
    assert!(none.is_empty());
}

#[test]
fn retention_expires_unused_recipes_and_unlinks_delegations() {
    let mut v = vault_with_session();
    v.upsert_recipe(recipe("r1")).unwrap();
    v.record_delegation(delegation("s1", Some("r1"), "2026-12-15T08:00:00Z"))
        .unwrap();
    let far_future = parse_rfc3339_ms("2030-01-01T00:00:00Z").unwrap();
    let policy = RetentionPolicy {
        local_raw_ttl_days: None,
        ..RetentionPolicy::default()
    };
    let report = v.apply_retention_at(&policy, far_future).unwrap();
    assert_eq!(report.tooling_recipes, 1);
    assert_eq!(v.data().delegation_events[0].recipe_id, None);
}
