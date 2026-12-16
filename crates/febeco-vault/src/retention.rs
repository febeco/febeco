//! Per-privacy-tier TTLs and size caps.

use febeco_contracts::context_vault::PrivacyTier;
use serde::{Deserialize, Serialize};

use crate::time::parse_rfc3339_ms;
use crate::Vault;

const DAY_MS: i64 = 86_400_000;

/// How long each privacy tier is kept, plus hard row caps. `None` keeps forever.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RetentionPolicy {
    /// Tier 0 raw data (default 30 days).
    pub local_raw_ttl_days: Option<u32>,
    /// Tier 1 derived data (default 365 days).
    pub local_derived_ttl_days: Option<u32>,
    /// Tier 2 anonymized data (default: keep).
    pub anonymized_ttl_days: Option<u32>,
    /// Keep at most this many episodes, dropping the oldest (default 10 000).
    pub max_episodes: Option<usize>,
    /// Keep at most this many delegation events, dropping the oldest (default 50 000).
    pub max_delegation_events: Option<usize>,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            local_raw_ttl_days: Some(30),
            local_derived_ttl_days: Some(365),
            anonymized_ttl_days: None,
            max_episodes: Some(10_000),
            max_delegation_events: Some(50_000),
        }
    }
}

impl RetentionPolicy {
    /// A policy that never deletes anything.
    pub fn keep_all() -> Self {
        Self {
            local_raw_ttl_days: None,
            local_derived_ttl_days: None,
            anonymized_ttl_days: None,
            max_episodes: None,
            max_delegation_events: None,
        }
    }

    fn ttl_ms(&self, tier: PrivacyTier) -> Option<i64> {
        let days = match tier {
            PrivacyTier::LocalRaw => self.local_raw_ttl_days,
            PrivacyTier::LocalDerived => self.local_derived_ttl_days,
            PrivacyTier::AnonymizedShareable => self.anonymized_ttl_days,
        }?;
        Some(i64::from(days) * DAY_MS)
    }

    /// True when a row of `tier` stamped `ts` has outlived its TTL at `now_ms`.
    /// Unparseable timestamps are never treated as expired.
    pub fn is_expired(&self, tier: PrivacyTier, ts: &str, now_ms: i64) -> bool {
        match (self.ttl_ms(tier), parse_rfc3339_ms(ts)) {
            (Some(ttl), Some(at)) => at < now_ms - ttl,
            _ => false,
        }
    }
}

/// Rows removed by one retention pass.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct RetentionReport {
    pub evaluated_at: String,
    pub context_sessions: usize,
    pub taste_transitions: usize,
    pub attention_signals: usize,
    pub tooling_recipes: usize,
    pub delegation_events: usize,
    pub episodes: usize,
    /// Rows removed through `ON DELETE CASCADE` from expired sessions.
    pub cascaded: usize,
}

impl RetentionReport {
    pub fn total(&self) -> usize {
        self.context_sessions
            + self.taste_transitions
            + self.attention_signals
            + self.tooling_recipes
            + self.delegation_events
            + self.episodes
            + self.cascaded
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }
}

fn retain_count<T>(v: &mut Vec<T>, keep: impl FnMut(&T) -> bool) -> usize {
    let before = v.len();
    v.retain(keep);
    before - v.len()
}

/// Drops the oldest rows (by parsed timestamp) until `v.len() <= cap`.
fn cap_oldest<T>(v: &mut Vec<T>, cap: Option<usize>, ts: impl Fn(&T) -> &str) -> usize {
    let Some(cap) = cap else { return 0 };
    if v.len() <= cap {
        return 0;
    }
    let excess = v.len() - cap;
    v.sort_by_key(|item| parse_rfc3339_ms(ts(item)).unwrap_or(i64::MIN));
    v.drain(..excess);
    excess
}

pub(crate) fn apply(vault: &mut Vault, policy: &RetentionPolicy, now_ms: i64) -> RetentionReport {
    let mut report = RetentionReport::default();

    // Sessions expire by their end (or start) time; children cascade.
    let expired_sessions: Vec<String> = vault
        .data()
        .context_sessions
        .values()
        .filter(|s| {
            let ts = s.ended_at.as_deref().unwrap_or(&s.started_at);
            policy.is_expired(s.privacy_tier, ts, now_ms)
        })
        .map(|s| s.session_id.clone())
        .collect();
    for sid in &expired_sessions {
        vault.data_mut().context_sessions.remove(sid);
        report.cascaded += vault.cascade_session(sid);
    }
    report.context_sessions = expired_sessions.len();

    let expired_recipes: Vec<String> = vault
        .data()
        .tooling_recipes
        .values()
        .filter(|r| {
            let ts = r.last_run_at.as_deref().unwrap_or(&r.updated_at);
            policy.is_expired(r.recipe.privacy_tier, ts, now_ms)
        })
        .map(|r| r.recipe.recipe_id.clone())
        .collect();
    for rid in &expired_recipes {
        vault.data_mut().tooling_recipes.remove(rid);
        vault.unlink_recipe(rid);
    }
    report.tooling_recipes = expired_recipes.len();

    let d = vault.data_mut();
    report.taste_transitions = retain_count(&mut d.taste_transitions, |t| {
        !policy.is_expired(t.privacy_tier, &t.occurred_at, now_ms)
    });
    report.attention_signals = retain_count(&mut d.attention_signals, |a| {
        !policy.is_expired(a.privacy_tier, &a.recorded_at, now_ms)
    });
    report.delegation_events = retain_count(&mut d.delegation_events, |e| {
        !policy.is_expired(e.privacy_tier, &e.occurred_at, now_ms)
    });
    report.episodes = retain_count(&mut d.episodes, |e| {
        !policy.is_expired(e.privacy_tier, &e.recorded_at, now_ms)
    });

    report.episodes += cap_oldest(&mut d.episodes, policy.max_episodes, |e| &e.recorded_at);
    report.delegation_events += cap_oldest(
        &mut d.delegation_events,
        policy.max_delegation_events,
        |e| &e.occurred_at,
    );
    report
}
