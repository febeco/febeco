//! Integration: classify -> ticket -> human decision -> verify -> delegation log in the vault.

use febeco_contracts::ExpertKind;
use febeco_safety::{
    ActionContext, ActionFirewall, ApprovalError, ApprovalGate, FirewallDecision, FirewallPolicy,
    RiskCategory, RiskLevel,
};
use febeco_vault::{
    ContextSession, DelegationEvent, DelegationStatus, EpisodeKind, EpisodeQuery, NewEpisode,
    PilotMode, PrivacyTier, Vault,
};

fn vault() -> Vault {
    let mut v = Vault::in_memory();
    v.start_session(ContextSession {
        session_id: "s1".into(),
        started_at: "2026-12-15T08:00:00Z".into(),
        ended_at: None,
        pilot_mode: PilotMode::BackgroundAgent,
        expert_kind: ExpertKind::AgentTurbo,
        primary_category: "shopping".into(),
        active_tab_count: 1,
        privacy_tier: PrivacyTier::LocalRaw,
    })
    .unwrap();
    v
}

fn log(v: &mut Vault, host: &str, status: DelegationStatus, decision: FirewallDecision) {
    v.record_delegation(DelegationEvent {
        session_id: "s1".into(),
        recipe_id: None,
        task_category: "shopping".into(),
        host_pattern: host.into(),
        status,
        firewall_decision: decision,
        steps_count: 1,
        elapsed_ms: 10,
        saved_estimate_ms: 0,
        error_code: None,
        privacy_tier: PrivacyTier::LocalRaw,
        occurred_at: "2026-12-15T08:05:00Z".into(),
    })
    .unwrap();
}

#[test]
fn approved_checkout_is_logged_as_human_approved() {
    let firewall = ActionFirewall::default();
    let mut gate = ApprovalGate::default();
    let mut v = vault();

    let ctx = ActionContext {
        url: Some("https://shop.example.com/cart?session=abc".into()),
        action: Some("click".into()),
        target: Some("결제하기".into()),
        ..Default::default()
    };
    let verdict = firewall.classify(&ctx);
    assert_eq!(verdict.level, RiskLevel::RequireApproval);
    assert!(verdict.categories.contains(&RiskCategory::Payment));

    let ticket = gate.request(&ctx, &verdict).unwrap().expect("ticket");
    assert!(!ticket.summary.contains("abc"), "{}", ticket.summary);
    log(
        &mut v,
        &verdict.masked_url.clone().unwrap(),
        DelegationStatus::NeedsHuman,
        FirewallDecision::NotRequired,
    );

    gate.approve(&ticket.ticket_id).unwrap();
    let decision = gate.verify(&ticket.ticket_id, &ctx).unwrap();
    log(
        &mut v,
        "https://shop.example.com/cart",
        DelegationStatus::Completed,
        decision,
    );

    v.record_episode(NewEpisode {
        session_id: Some("s1".into()),
        kind: EpisodeKind::FirewallDecision,
        title: format!("approved {}", ticket.ticket_id),
        content: verdict.summary(),
        tags: vec!["firewall".into()],
        ..Default::default()
    })
    .unwrap();

    let events = v.delegations_for_session("s1");
    assert_eq!(events.len(), 2);
    assert_eq!(
        events[0].host_pattern,
        "https://shop.example.com/cart?session=[REDACTED]"
    );
    assert_eq!(events[1].firewall_decision, FirewallDecision::HumanApproved);
    let hits = v.search_episodes(&EpisodeQuery {
        kind: Some(EpisodeKind::FirewallDecision),
        ..Default::default()
    });
    assert_eq!(hits.len(), 1);
    assert!(hits[0].episode.content.contains("pays or purchases"));
}

#[test]
fn denied_and_blocked_actions_never_run() {
    let firewall = ActionFirewall::new(FirewallPolicy {
        blocked_domains: vec!["evil.example".into()],
        ..FirewallPolicy::default()
    });
    let mut gate = ApprovalGate::default();

    let send = ActionContext {
        url: Some("https://mail.example.com/compose".into()),
        action: Some("click".into()),
        target: Some("Send".into()),
        ..Default::default()
    };
    let ticket = gate
        .request(&send, &firewall.classify(&send))
        .unwrap()
        .unwrap();
    let denied = gate.deny(&ticket.ticket_id).unwrap();
    assert_eq!(
        denied.firewall_decision(),
        Some(FirewallDecision::HumanDenied)
    );
    assert!(matches!(
        gate.verify(&ticket.ticket_id, &send),
        Err(ApprovalError::Denied(_))
    ));

    let exfil = ActionContext {
        url: Some("https://upload.evil.example/x".into()),
        action: Some("type".into()),
        target: Some("paste".into()),
        text: Some("Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl".into()),
        ..Default::default()
    };
    let verdict = firewall.classify(&exfil);
    assert_eq!(verdict.level, RiskLevel::Block);
    assert!(verdict.categories.contains(&RiskCategory::BlockedDomain));
    assert!(verdict.categories.contains(&RiskCategory::SecretExposure));
    assert!(!serde_json::to_string(&verdict).unwrap().contains("eyJ"));
    assert!(matches!(
        gate.request(&exfil, &verdict),
        Err(ApprovalError::Blocked(_))
    ));
}
