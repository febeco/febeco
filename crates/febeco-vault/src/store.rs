//! The vault itself: in-memory tables mirroring `local_context_vault.sql`, with atomic
//! JSON persistence.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use febeco_contracts::context_vault::{
    AnonymizedToolingPattern, AttentionSignal, CategoryImmersionScore, ContextSession,
    DelegationEvent, PrivacyTier, TasteTransition, ToolingRecipe,
};
use serde::{Deserialize, Serialize};

use crate::memory::{self, normalize_tags, Episode, EpisodeHit, EpisodeQuery, NewEpisode};
use crate::retention::{RetentionPolicy, RetentionReport};
use crate::scrub::{scrub_text, scrub_url, scrub_with_report, PiiKind};
use crate::time::{format_epoch_ms, now_epoch_ms, now_rfc3339, parse_rfc3339_ms};
use crate::{VaultError, VaultResult};

/// On-disk format version. Bump on incompatible layout changes.
pub const VAULT_SCHEMA_VERSION: u32 = 1;

const MAX_TEXT_CHARS: usize = 16_384;
const MAX_TAGS: usize = 32;

/// A `tooling_recipes` row: the recipe plus its bookkeeping timestamps.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecipeRecord {
    #[serde(flatten)]
    pub recipe: ToolingRecipe,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<String>,
}

/// Everything the vault stores. Serialized as one JSON document.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VaultData {
    pub schema_version: u32,
    #[serde(default)]
    pub context_sessions: BTreeMap<String, ContextSession>,
    #[serde(default)]
    pub taste_transitions: Vec<TasteTransition>,
    #[serde(default)]
    pub attention_signals: Vec<AttentionSignal>,
    #[serde(default)]
    pub tooling_recipes: BTreeMap<String, RecipeRecord>,
    #[serde(default)]
    pub delegation_events: Vec<DelegationEvent>,
    #[serde(default)]
    pub episodes: Vec<Episode>,
    #[serde(default)]
    pub next_episode_seq: u64,
}

impl Default for VaultData {
    fn default() -> Self {
        Self {
            schema_version: VAULT_SCHEMA_VERSION,
            context_sessions: BTreeMap::new(),
            taste_transitions: Vec::new(),
            attention_signals: Vec::new(),
            tooling_recipes: BTreeMap::new(),
            delegation_events: Vec::new(),
            episodes: Vec::new(),
            next_episode_seq: 0,
        }
    }
}

/// Row counts, for status displays.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultStats {
    pub persistent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub context_sessions: usize,
    pub taste_transitions: usize,
    pub attention_signals: usize,
    pub tooling_recipes: usize,
    pub delegation_events: usize,
    pub episodes: usize,
}

/// Tier 2 export bundle. Only produced by an explicit call (opt-in).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ShareableExport {
    pub schema_version: u32,
    pub exported_at: String,
    pub privacy_tier: PrivacyTier,
    pub patterns: Vec<AnonymizedToolingPattern>,
    /// Recipes dropped because residual PII survived anonymization, or below `min_runs`.
    pub withheld: usize,
}

/// The local-first Context Vault.
#[derive(Debug, Clone)]
pub struct Vault {
    path: Option<PathBuf>,
    data: VaultData,
}

impl Default for Vault {
    fn default() -> Self {
        Self::in_memory()
    }
}

impl Vault {
    /// A vault that never touches the disk.
    pub fn in_memory() -> Self {
        Self {
            path: None,
            data: VaultData::default(),
        }
    }

    /// Opens (or lazily creates) a vault file. The file is written on the first mutation.
    pub fn open(path: impl Into<PathBuf>) -> VaultResult<Self> {
        let path = path.into();
        let data = match fs::read(&path) {
            Ok(bytes) => Self::decode(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => VaultData::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            path: Some(path),
            data,
        })
    }

    fn decode(bytes: &[u8]) -> VaultResult<VaultData> {
        let data: VaultData =
            serde_json::from_slice(bytes).map_err(|e| VaultError::Corrupt(e.to_string()))?;
        if data.schema_version > VAULT_SCHEMA_VERSION {
            return Err(VaultError::UnsupportedSchema {
                found: data.schema_version,
                supported: VAULT_SCHEMA_VERSION,
            });
        }
        Ok(data)
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn data(&self) -> &VaultData {
        &self.data
    }

    pub fn stats(&self) -> VaultStats {
        VaultStats {
            persistent: self.path.is_some(),
            path: self.path.as_ref().map(|p| p.display().to_string()),
            context_sessions: self.data.context_sessions.len(),
            taste_transitions: self.data.taste_transitions.len(),
            attention_signals: self.data.attention_signals.len(),
            tooling_recipes: self.data.tooling_recipes.len(),
            delegation_events: self.data.delegation_events.len(),
            episodes: self.data.episodes.len(),
        }
    }

    /// Atomically writes the vault: temp file in the same directory, fsync, rename.
    /// A no-op for in-memory vaults.
    pub fn save(&self) -> VaultResult<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let bytes =
            serde_json::to_vec(&self.data).map_err(|e| VaultError::Corrupt(e.to_string()))?;
        atomic_write(path, &bytes)
    }

    fn commit(&mut self) -> VaultResult<()> {
        self.save()
    }

    // ---------------------------------------------------------------- sessions

    /// Inserts or replaces a `context_sessions` row.
    pub fn start_session(&mut self, mut session: ContextSession) -> VaultResult<()> {
        require_id("session_id", &session.session_id)?;
        require_ts("started_at", &session.started_at)?;
        if let Some(ended) = &session.ended_at {
            require_ts("ended_at", ended)?;
        }
        session.primary_category = category(&session.primary_category, "general");
        self.data
            .context_sessions
            .insert(session.session_id.clone(), session);
        self.commit()
    }

    pub fn end_session(&mut self, session_id: &str, ended_at: Option<&str>) -> VaultResult<()> {
        let ended_at = ended_at.map(str::to_string).unwrap_or_else(now_rfc3339);
        require_ts("ended_at", &ended_at)?;
        let session = self
            .data
            .context_sessions
            .get_mut(session_id)
            .ok_or_else(|| VaultError::NotFound(format!("session {session_id}")))?;
        session.ended_at = Some(ended_at);
        self.commit()
    }

    pub fn session(&self, session_id: &str) -> Option<&ContextSession> {
        self.data.context_sessions.get(session_id)
    }

    /// Deletes a session and, like `ON DELETE CASCADE`, every row that references it.
    pub fn delete_session(&mut self, session_id: &str) -> VaultResult<usize> {
        if self.data.context_sessions.remove(session_id).is_none() {
            return Err(VaultError::NotFound(format!("session {session_id}")));
        }
        let removed = self.cascade_session(session_id);
        self.commit()?;
        Ok(removed)
    }

    pub(crate) fn cascade_session(&mut self, session_id: &str) -> usize {
        let d = &mut self.data;
        let before = d.taste_transitions.len()
            + d.attention_signals.len()
            + d.delegation_events.len()
            + d.episodes.len();
        d.taste_transitions.retain(|t| t.session_id != session_id);
        d.attention_signals.retain(|a| a.session_id != session_id);
        d.delegation_events.retain(|e| e.session_id != session_id);
        d.episodes
            .retain(|e| e.session_id.as_deref() != Some(session_id));
        before
            - (d.taste_transitions.len()
                + d.attention_signals.len()
                + d.delegation_events.len()
                + d.episodes.len())
    }

    fn require_session(&self, session_id: &str) -> VaultResult<()> {
        if self.data.context_sessions.contains_key(session_id) {
            Ok(())
        } else {
            Err(VaultError::Invalid(format!(
                "unknown session_id '{session_id}' (FOREIGN KEY context_sessions)"
            )))
        }
    }

    // ------------------------------------------------------------- transitions

    pub fn record_transition(&mut self, mut t: TasteTransition) -> VaultResult<()> {
        self.require_session(&t.session_id)?;
        require_ts("occurred_at", &t.occurred_at)?;
        t.from_category = category(&t.from_category, "general");
        t.to_category = category(&t.to_category, "general");
        t.from_host_hash = ensure_host_hash(&t.from_host_hash);
        t.to_host_hash = ensure_host_hash(&t.to_host_hash);
        self.data.taste_transitions.push(t);
        self.commit()
    }

    pub fn transitions_for_session(&self, session_id: &str) -> Vec<&TasteTransition> {
        self.data
            .taste_transitions
            .iter()
            .filter(|t| t.session_id == session_id)
            .collect()
    }

    // --------------------------------------------------------------- attention

    pub fn record_attention(&mut self, mut a: AttentionSignal) -> VaultResult<()> {
        self.require_session(&a.session_id)?;
        require_ts("recorded_at", &a.recorded_at)?;
        if !a.scroll_depth_pct.is_finite() || !(0.0..=100.0).contains(&a.scroll_depth_pct) {
            return Err(VaultError::Invalid(format!(
                "scroll_depth_pct {} must be within 0..=100",
                a.scroll_depth_pct
            )));
        }
        a.category = category(&a.category, "general");
        a.host_hash = ensure_host_hash(&a.host_hash);
        self.data.attention_signals.push(a);
        self.commit()
    }

    /// Rust port of the `v_category_immersion_score` view, sorted by category.
    pub fn category_immersion_scores(&self) -> Vec<CategoryImmersionScore> {
        #[derive(Default)]
        struct Acc {
            sessions: Vec<String>,
            n: u64,
            active: u64,
            passive: u64,
            media: u64,
            scroll: f64,
            interactions: u64,
            interruptions: u64,
        }
        let mut groups: BTreeMap<&str, Acc> = BTreeMap::new();
        for s in &self.data.attention_signals {
            let acc = groups.entry(s.category.as_str()).or_default();
            if !acc.sessions.contains(&s.session_id) {
                acc.sessions.push(s.session_id.clone());
            }
            acc.n += 1;
            acc.active += s.active_dwell_ms;
            acc.passive += s.passive_dwell_ms;
            acc.media += s.media_play_ms;
            acc.scroll += s.scroll_depth_pct;
            acc.interactions += u64::from(s.interaction_count);
            acc.interruptions += u64::from(s.interruption_count);
        }
        groups
            .into_iter()
            .map(|(cat, a)| {
                let total = a.active + a.passive;
                let active_ratio = a.active as f64 / if total > 0 { total as f64 } else { 1.0 };
                let media_ratio =
                    (a.media as f64 / if a.active > 0 { a.active as f64 } else { 1.0 }).min(1.0);
                let avg_scroll = a.scroll / a.n as f64;
                let penalty = (a.interruptions as f64 / a.n as f64 * 10.0).min(30.0);
                let score =
                    (50.0 * active_ratio + 25.0 * media_ratio + 25.0 * (avg_scroll / 100.0)
                        - penalty)
                        .clamp(0.0, 100.0);
                CategoryImmersionScore {
                    category: cat.to_string(),
                    session_count: a.sessions.len() as u64,
                    signal_count: a.n,
                    total_active_dwell_ms: a.active,
                    total_passive_dwell_ms: a.passive,
                    total_media_play_ms: a.media,
                    avg_scroll_depth_pct: round_to(avg_scroll, 2),
                    total_interactions: a.interactions,
                    total_interruptions: a.interruptions,
                    active_ratio: round_to(active_ratio, 4),
                    immersion_score: round_to(score, 2),
                }
            })
            .collect()
    }

    // ----------------------------------------------------------------- recipes

    /// Inserts or updates a `tooling_recipes` row. Text and step literals are scrubbed:
    /// personal values belong in `input_schema` parameters, never stored as plaintext secrets.
    pub fn upsert_recipe(&mut self, recipe: ToolingRecipe) -> VaultResult<&RecipeRecord> {
        require_id("recipe_id", &recipe.recipe_id)?;
        if recipe.name.trim().is_empty() {
            return Err(VaultError::Invalid("recipe name must not be empty".into()));
        }
        if !recipe.avg_elapsed_ms.is_finite() || recipe.avg_elapsed_ms < 0.0 {
            return Err(VaultError::Invalid("avg_elapsed_ms must be >= 0".into()));
        }
        if recipe.success_count > recipe.run_count {
            return Err(VaultError::Invalid(
                "success_count must not exceed run_count".into(),
            ));
        }
        let recipe = sanitize_recipe(&recipe);
        let now = now_rfc3339();
        let id = recipe.recipe_id.clone();
        match self.data.tooling_recipes.get_mut(&id) {
            Some(existing) => {
                existing.recipe = recipe;
                existing.updated_at = now;
            }
            None => {
                self.data.tooling_recipes.insert(
                    id.clone(),
                    RecipeRecord {
                        recipe,
                        created_at: now.clone(),
                        updated_at: now,
                        last_run_at: None,
                    },
                );
            }
        }
        self.commit()?;
        Ok(&self.data.tooling_recipes[&id])
    }

    /// Updates `run_count`, `success_count`, the running `avg_elapsed_ms` and `last_run_at`.
    pub fn record_recipe_run(
        &mut self,
        recipe_id: &str,
        success: bool,
        elapsed_ms: u64,
    ) -> VaultResult<&RecipeRecord> {
        let now = now_rfc3339();
        let rec = self
            .data
            .tooling_recipes
            .get_mut(recipe_id)
            .ok_or_else(|| VaultError::NotFound(format!("recipe {recipe_id}")))?;
        let r = &mut rec.recipe;
        let prev_total = r.avg_elapsed_ms * r.run_count as f64;
        r.run_count += 1;
        if success {
            r.success_count += 1;
        }
        r.avg_elapsed_ms = round_to((prev_total + elapsed_ms as f64) / r.run_count as f64, 3);
        rec.updated_at = now.clone();
        rec.last_run_at = Some(now);
        self.commit()?;
        Ok(&self.data.tooling_recipes[recipe_id])
    }

    pub fn recipe(&self, recipe_id: &str) -> Option<&RecipeRecord> {
        self.data.tooling_recipes.get(recipe_id)
    }

    /// Deletes a recipe; delegation rows keep existing with `recipe_id = NULL`.
    pub fn delete_recipe(&mut self, recipe_id: &str) -> VaultResult<()> {
        if self.data.tooling_recipes.remove(recipe_id).is_none() {
            return Err(VaultError::NotFound(format!("recipe {recipe_id}")));
        }
        self.unlink_recipe(recipe_id);
        self.commit()
    }

    pub(crate) fn unlink_recipe(&mut self, recipe_id: &str) {
        for e in &mut self.data.delegation_events {
            if e.recipe_id.as_deref() == Some(recipe_id) {
                e.recipe_id = None;
            }
        }
    }

    /// Opt-in Tier 2 export: every recipe with at least `min_runs` runs, anonymized and then
    /// re-scanned; any pattern still containing something the scrubber flags is withheld.
    pub fn export_shareable(&self, min_runs: u64) -> ShareableExport {
        let mut patterns = Vec::new();
        let mut withheld = 0;
        for rec in self.data.tooling_recipes.values() {
            if rec.recipe.run_count < min_runs {
                withheld += 1;
                continue;
            }
            let pattern = rec.recipe.to_anonymized_pattern();
            let clean = serde_json::to_string(&pattern)
                .map(|json| scrub_with_report(&json).is_clean())
                .unwrap_or(false);
            if clean && pattern.privacy_tier.is_shareable() {
                patterns.push(pattern);
            } else {
                withheld += 1;
            }
        }
        patterns.sort_by(|a, b| a.pattern_fingerprint.cmp(&b.pattern_fingerprint));
        patterns.dedup_by(|a, b| a.pattern_fingerprint == b.pattern_fingerprint);
        ShareableExport {
            schema_version: VAULT_SCHEMA_VERSION,
            exported_at: now_rfc3339(),
            privacy_tier: PrivacyTier::AnonymizedShareable,
            patterns,
            withheld,
        }
    }

    // ------------------------------------------------------------- delegations

    pub fn record_delegation(&mut self, mut e: DelegationEvent) -> VaultResult<()> {
        self.require_session(&e.session_id)?;
        require_ts("occurred_at", &e.occurred_at)?;
        if let Some(rid) = &e.recipe_id {
            if !self.data.tooling_recipes.contains_key(rid) {
                return Err(VaultError::Invalid(format!(
                    "unknown recipe_id '{rid}' (FOREIGN KEY tooling_recipes)"
                )));
            }
        }
        e.task_category = category(&e.task_category, "general");
        e.host_pattern = scrub_url(e.host_pattern.trim());
        e.error_code = e.error_code.as_deref().map(scrub_text);
        self.data.delegation_events.push(e);
        self.commit()
    }

    pub fn delegations_for_session(&self, session_id: &str) -> Vec<&DelegationEvent> {
        self.data
            .delegation_events
            .iter()
            .filter(|e| e.session_id == session_id)
            .collect()
    }

    // ---------------------------------------------------------------- episodes

    /// Scrubs and stores an episodic memory; returns the stored copy.
    pub fn record_episode(&mut self, new: NewEpisode) -> VaultResult<Episode> {
        if let Some(sid) = &new.session_id {
            self.require_session(sid)?;
        }
        let title = new.title.trim();
        if title.is_empty() {
            return Err(VaultError::Invalid(
                "episode title must not be empty".into(),
            ));
        }
        if new.tags.len() > MAX_TAGS {
            return Err(VaultError::Invalid(format!("at most {MAX_TAGS} tags")));
        }
        let recorded_at = match new.recorded_at {
            Some(ts) => {
                require_ts("recorded_at", &ts)?;
                ts
            }
            None => now_rfc3339(),
        };
        let mut redactions: Vec<PiiKind> = Vec::new();
        let mut clean = |s: &str| {
            let r = scrub_with_report(&truncate_chars(s, MAX_TEXT_CHARS));
            redactions.extend(r.findings);
            r.text
        };
        let title = clean(title);
        let content = clean(&new.content);
        let tags: Vec<String> = new.tags.iter().map(|t| clean(t)).collect();
        let url = new.url.as_deref().map(str::trim).filter(|u| !u.is_empty());
        let (url, host) = match url {
            Some(u) => {
                let scrubbed = scrub_url(u);
                if scrubbed != u {
                    redactions.push(PiiKind::SecretParam);
                }
                (Some(scrubbed), extract_host(u))
            }
            None => (None, None),
        };
        redactions.sort();
        redactions.dedup();

        self.data.next_episode_seq += 1;
        let episode = Episode {
            episode_id: format!("ep_{:08}", self.data.next_episode_seq),
            session_id: new.session_id,
            kind: new.kind,
            title,
            content,
            tags: normalize_tags(&tags),
            url,
            host,
            privacy_tier: new.privacy_tier.unwrap_or(PrivacyTier::LocalRaw),
            recorded_at,
            redactions,
        };
        self.data.episodes.push(episode.clone());
        self.commit()?;
        Ok(episode)
    }

    pub fn episode(&self, episode_id: &str) -> Option<&Episode> {
        self.data
            .episodes
            .iter()
            .find(|e| e.episode_id == episode_id)
    }

    pub fn delete_episode(&mut self, episode_id: &str) -> VaultResult<()> {
        let before = self.data.episodes.len();
        self.data.episodes.retain(|e| e.episode_id != episode_id);
        if self.data.episodes.len() == before {
            return Err(VaultError::NotFound(format!("episode {episode_id}")));
        }
        self.commit()
    }

    pub fn search_episodes(&self, query: &EpisodeQuery) -> Vec<EpisodeHit> {
        memory::search(self.data.episodes.iter(), query)
    }

    // --------------------------------------------------------------- retention

    /// Applies TTL and size caps at `now`, then persists.
    pub fn apply_retention(&mut self, policy: &RetentionPolicy) -> VaultResult<RetentionReport> {
        self.apply_retention_at(policy, now_epoch_ms())
    }

    pub fn apply_retention_at(
        &mut self,
        policy: &RetentionPolicy,
        now_ms: i64,
    ) -> VaultResult<RetentionReport> {
        let report = crate::retention::apply(self, policy, now_ms);
        if !report.is_empty() {
            self.commit()?;
        }
        Ok(RetentionReport {
            evaluated_at: format_epoch_ms(now_ms),
            ..report
        })
    }

    pub(crate) fn data_mut(&mut self) -> &mut VaultData {
        &mut self.data
    }
}

/// Scrubs a recipe's free text, host pattern and step literals for local storage.
pub fn sanitize_recipe(recipe: &ToolingRecipe) -> ToolingRecipe {
    let mut r = recipe.clone();
    r.recipe_id = r.recipe_id.trim().to_string();
    r.name = scrub_text(r.name.trim());
    r.description = scrub_text(&r.description);
    r.category = category(&r.category, "general");
    r.target_host_pattern = scrub_url(r.target_host_pattern.trim());
    for step in &mut r.steps {
        step.target_selector = scrub_text(&step.target_selector);
        step.literal_value = step.literal_value.as_deref().map(scrub_text);
    }
    r
}

/// Stable, non-reversible digest of a host (scheme, path, port, userinfo and `www.` ignored).
pub fn host_hash(host_or_url: &str) -> String {
    let host = extract_host(host_or_url).unwrap_or_default();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in b"febeco-host:".iter().chain(host.as_bytes()) {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("h_{hash:016x}")
}

/// True for values produced by [`host_hash`].
pub fn is_host_hash(value: &str) -> bool {
    value.len() == 18
        && value.starts_with("h_")
        && value[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

fn ensure_host_hash(value: &str) -> String {
    let v = value.trim();
    if is_host_hash(v) {
        v.to_string()
    } else {
        host_hash(v)
    }
}

pub(crate) fn extract_host(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_lowercase();
    if let Some(i) = s.find("://") {
        s = s[i + 3..].to_string();
    }
    if let Some(i) = s.find(['/', '?', '#']) {
        s.truncate(i);
    }
    if let Some(i) = s.rfind('@') {
        s = s[i + 1..].to_string();
    }
    if !s.starts_with('[') {
        if let Some(i) = s.rfind(':') {
            s.truncate(i);
        }
    }
    let s = s.trim_matches('.').to_string();
    (!s.is_empty()).then_some(s)
}

fn category(raw: &str, fallback: &str) -> String {
    let c = scrub_text(raw.trim());
    if c.is_empty() {
        fallback.to_string()
    } else {
        c
    }
}

fn require_id(field: &str, value: &str) -> VaultResult<()> {
    if value.trim().is_empty() {
        Err(VaultError::Invalid(format!("{field} must not be empty")))
    } else {
        Ok(())
    }
}

fn require_ts(field: &str, value: &str) -> VaultResult<()> {
    parse_rfc3339_ms(value)
        .map(|_| ())
        .ok_or_else(|| VaultError::Invalid(format!("{field} '{value}' is not an RFC 3339 time")))
}

fn round_to(v: f64, places: i32) -> f64 {
    let f = 10f64.powi(places);
    (v * f).round() / f
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn atomic_write(path: &Path, bytes: &[u8]) -> VaultResult<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "vault.json".into());
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    #[cfg(unix)]
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}
