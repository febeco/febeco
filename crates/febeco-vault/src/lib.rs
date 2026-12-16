//! Febeco Local Context Vault.
//!
//! A local-first, dependency-light implementation of the `febeco_contracts::context_vault`
//! types and the `docs/schema/local_context_vault.sql` semantics:
//!
//! - **Atomic persistence**: one JSON document per vault, written to a temp file, fsynced and
//!   renamed over the old file (crash-safe on Linux and Windows). No SQLite build dependency.
//! - **Schema semantics**: the SQL `CHECK` constraints, foreign keys (`ON DELETE CASCADE` /
//!   `SET NULL`) and the `v_category_immersion_score` view are enforced in Rust.
//! - **Automatic scrubbing**: every free-text field is passed through [`scrub`] before it is
//!   stored, and raw hosts are replaced with [`host_hash`] digests in Tier 1 tables.
//! - **Episodic memory**: scrubbed notes/observations searchable by text, tag, kind and time.
//! - **Retention**: per-privacy-tier TTLs and size caps ([`RetentionPolicy`]).
//! - **Sharing**: opt-in export of Tier 2 [`AnonymizedToolingPattern`]s that are re-checked for
//!   any residual PII before they leave the vault.

pub mod memory;
pub mod retention;
pub mod scrub;
mod store;
pub mod time;

#[cfg(test)]
mod tests;

pub use febeco_contracts::context_vault::{
    AnonymizedToolingPattern, AttentionSignal, CategoryImmersionScore, ContextSession,
    DelegationEvent, DelegationStatus, FirewallDecision, PilotMode, PrivacyTier, RecipeStep,
    RecipeTriggerKind, TasteTransition, ToolingRecipe, TransitionKind,
};
pub use memory::{Episode, EpisodeHit, EpisodeKind, EpisodeQuery, NewEpisode};
pub use retention::{RetentionPolicy, RetentionReport};
pub use scrub::{
    contains_sensitive, scrub_text, scrub_url, scrub_with_report, PiiKind, ScrubReport,
};
pub use store::{
    host_hash, is_host_hash, sanitize_recipe, RecipeRecord, ShareableExport, Vault, VaultData,
    VaultStats, VAULT_SCHEMA_VERSION,
};

/// Errors raised by the vault.
#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("vault io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("vault file is corrupt: {0}")]
    Corrupt(String),
    #[error("vault schema version {found} is newer than supported version {supported}")]
    UnsupportedSchema { found: u32, supported: u32 },
    #[error("invalid record: {0}")]
    Invalid(String),
    #[error("not found: {0}")]
    NotFound(String),
}

pub type VaultResult<T> = Result<T, VaultError>;
