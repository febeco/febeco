//! Episodic memory: scrubbed, searchable notes about what happened in a session.

use febeco_contracts::context_vault::PrivacyTier;
use serde::{Deserialize, Serialize};

use crate::scrub::PiiKind;
use crate::time::parse_rfc3339_ms;

pub const DEFAULT_QUERY_LIMIT: usize = 20;
pub const MAX_QUERY_LIMIT: usize = 200;

/// What an episode describes.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeKind {
    #[default]
    Note,
    PageVisit,
    Observation,
    Delegation,
    RecipeRun,
    FirewallDecision,
}

/// A stored, already-scrubbed episodic memory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Episode {
    pub episode_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub kind: EpisodeKind,
    pub title: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Scrubbed URL (userinfo and secret query values masked).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Lower-cased host without port/userinfo, for host filters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default)]
    pub privacy_tier: PrivacyTier,
    pub recorded_at: String,
    /// Kinds of sensitive values that were masked on write.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redactions: Vec<PiiKind>,
}

/// Input for [`crate::Vault::record_episode`]; scrubbed before storage.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct NewEpisode {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub kind: EpisodeKind,
    pub title: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    /// Defaults to Tier 0 (`LocalRaw`).
    #[serde(default)]
    pub privacy_tier: Option<PrivacyTier>,
    /// Defaults to now.
    #[serde(default)]
    pub recorded_at: Option<String>,
}

/// Filters for [`crate::Vault::search_episodes`]. Every filter is optional.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct EpisodeQuery {
    /// Free-text terms; an episode must match at least one when given.
    #[serde(default)]
    pub text: Option<String>,
    /// Every listed tag must be present (case-insensitive).
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub kind: Option<EpisodeKind>,
    /// Host suffix filter, e.g. `example.com` also matches `www.example.com`.
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub until: Option<String>,
    /// Only episodes at or above this tier (e.g. `local_derived` hides raw Tier 0 notes).
    #[serde(default)]
    pub min_tier: Option<PrivacyTier>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// One search result.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EpisodeHit {
    pub score: f64,
    pub episode: Episode,
}

pub(crate) fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = tags
        .iter()
        .map(|t| t.trim().to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

pub(crate) fn terms(text: &str) -> Vec<String> {
    let mut out: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect();
    out.sort();
    out.dedup();
    out
}

fn count_term(haystack: &str, term: &str) -> usize {
    haystack.matches(term).count()
}

/// Scores and filters episodes; newest first on equal score.
pub(crate) fn search<'a>(
    episodes: impl Iterator<Item = &'a Episode>,
    query: &EpisodeQuery,
) -> Vec<EpisodeHit> {
    let query_terms = query.text.as_deref().map(terms).unwrap_or_default();
    let want_tags = normalize_tags(&query.tags);
    let since = query.since.as_deref().and_then(parse_rfc3339_ms);
    let until = query.until.as_deref().and_then(parse_rfc3339_ms);
    let host = query
        .host
        .as_deref()
        .map(|h| h.trim().trim_start_matches("*.").to_lowercase());
    let limit = query
        .limit
        .unwrap_or(DEFAULT_QUERY_LIMIT)
        .clamp(1, MAX_QUERY_LIMIT);

    let mut hits: Vec<(i64, EpisodeHit)> = episodes
        .filter(|e| query.session_id.is_none() || e.session_id == query.session_id)
        .filter(|e| query.kind.is_none_or(|k| e.kind == k))
        .filter(|e| query.min_tier.is_none_or(|t| e.privacy_tier >= t))
        .filter(|e| want_tags.iter().all(|t| e.tags.contains(t)))
        .filter(|e| match (&host, &e.host) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(want), Some(have)) => have == want || have.ends_with(&format!(".{want}")),
        })
        .filter_map(|e| {
            let at = parse_rfc3339_ms(&e.recorded_at).unwrap_or(0);
            if since.is_some_and(|s| at < s) || until.is_some_and(|u| at > u) {
                return None;
            }
            let score = if query_terms.is_empty() {
                0.0
            } else {
                let title = e.title.to_lowercase();
                let content = e.content.to_lowercase();
                let mut score = 0.0;
                let mut matched = 0usize;
                for term in &query_terms {
                    let t = count_term(&title, term) as f64 * 2.0
                        + count_term(&content, term).min(10) as f64
                        + if e.tags.iter().any(|tag| tag == term) {
                            3.0
                        } else {
                            0.0
                        };
                    if t > 0.0 {
                        matched += 1;
                    }
                    score += t;
                }
                if matched == 0 {
                    return None;
                }
                // Reward covering more distinct query terms.
                score * (matched as f64 / query_terms.len() as f64)
            };
            Some((
                at,
                EpisodeHit {
                    score: (score * 1000.0).round() / 1000.0,
                    episode: e.clone(),
                },
            ))
        })
        .collect();

    hits.sort_by(|(at_a, a), (at_b, b)| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(at_b.cmp(at_a))
            .then(b.episode.episode_id.cmp(&a.episode.episode_id))
    });
    hits.truncate(limit);
    hits.into_iter().map(|(_, h)| h).collect()
}
