use crate::ExpertKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 3-Tier privacy boundary enforced across the Local Context Vault.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Default)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyTier {
    /// Tier 0: Raw local device-only data (URLs, form literals, PII). Never leaves device.
    #[default]
    LocalRaw = 0,
    /// Tier 1: On-device derived models & personal recipes. Local by default, opt-in E2EE sync only.
    LocalDerived = 1,
    /// Tier 2: Zero-PII anonymized structural patterns eligible for explicit opt-in sharing.
    AnonymizedShareable = 2,
}

impl PrivacyTier {
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn is_shareable(self) -> bool {
        matches!(self, Self::AnonymizedShareable)
    }
}

/// Dual-Pilot execution mode recorded per context session.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PilotMode {
    #[default]
    ForegroundHuman,
    BackgroundAgent,
    DualPilot,
}

/// Classification of how a user moved between two browsing contexts.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    #[default]
    OrganicClick,
    TabSwitch,
    Recommendation,
    Search,
    AgentHandoff,
}

/// Lifecycle state of a background AI delegation event.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum DelegationStatus {
    #[default]
    Queued,
    Running,
    NeedsHuman,
    Approved,
    Completed,
    Failed,
    Cancelled,
}

/// Action Firewall decision captured alongside a delegation event.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum FirewallDecision {
    AutoAllowed,
    HumanApproved,
    HumanDenied,
    #[default]
    NotRequired,
}

/// How a personal automation recipe is invoked.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RecipeTriggerKind {
    Voice,
    #[default]
    Manual,
    Proactive,
    Schedule,
}

/// Axis 1: A bounded browsing/delegation session stored in `context_sessions`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextSession {
    pub session_id: String,
    pub started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    #[serde(default)]
    pub pilot_mode: PilotMode,
    #[serde(default)]
    pub expert_kind: ExpertKind,
    pub primary_category: String,
    pub active_tab_count: u32,
    #[serde(default)]
    pub privacy_tier: PrivacyTier,
}

/// Axis 2: Directed taste/context transition stored in `taste_transitions`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TasteTransition {
    pub session_id: String,
    pub from_category: String,
    pub to_category: String,
    pub from_host_hash: String,
    pub to_host_hash: String,
    #[serde(default)]
    pub transition_kind: TransitionKind,
    pub dwell_before_ms: u64,
    #[serde(default = "default_derived_tier")]
    pub privacy_tier: PrivacyTier,
    pub occurred_at: String,
}

/// Axis 3: Foreground attention & interruption signal stored in `attention_signals`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AttentionSignal {
    pub session_id: String,
    pub category: String,
    pub host_hash: String,
    #[serde(default)]
    pub expert_kind: ExpertKind,
    pub active_dwell_ms: u64,
    pub passive_dwell_ms: u64,
    pub media_play_ms: u64,
    pub scroll_depth_pct: f64,
    pub interaction_count: u32,
    pub interruption_count: u32,
    #[serde(default = "default_derived_tier")]
    pub privacy_tier: PrivacyTier,
    pub recorded_at: String,
}

/// Axis 4b: Background delegation execution record stored in `delegation_events`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DelegationEvent {
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipe_id: Option<String>,
    pub task_category: String,
    pub host_pattern: String,
    #[serde(default)]
    pub status: DelegationStatus,
    #[serde(default)]
    pub firewall_decision: FirewallDecision,
    pub steps_count: u32,
    pub elapsed_ms: u64,
    pub saved_estimate_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default)]
    pub privacy_tier: PrivacyTier,
    pub occurred_at: String,
}

/// A single executable step inside a personal `ToolingRecipe`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecipeStep {
    pub action_kind: String,
    pub target_selector: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub param_key: Option<String>,
    /// Optional local literal value (Tier 0/1 only — always stripped on anonymization).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub literal_value: Option<String>,
    #[serde(default)]
    pub requires_approval: bool,
}

/// Axis 4a: Reusable local personal automation recipe stored in `tooling_recipes`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolingRecipe {
    pub recipe_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub category: String,
    pub target_host_pattern: String,
    #[serde(default)]
    pub trigger_kind: RecipeTriggerKind,
    #[serde(default)]
    pub steps: Vec<RecipeStep>,
    #[serde(default)]
    pub input_schema: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub requires_approval: bool,
    #[serde(default = "default_derived_tier")]
    pub privacy_tier: PrivacyTier,
    #[serde(default)]
    pub run_count: u64,
    #[serde(default)]
    pub success_count: u64,
    #[serde(default)]
    pub avg_elapsed_ms: f64,
}

/// Zero-PII representation of a single recipe step.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnonymizedStep {
    pub action_kind: String,
    pub generalized_selector: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub param_slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_shape: Option<String>,
    pub requires_approval: bool,
}

/// Tier 2 zero-PII structural pattern produced by `ToolingRecipe::to_anonymized_pattern`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnonymizedToolingPattern {
    pub pattern_fingerprint: String,
    pub category: String,
    pub generalized_host_pattern: String,
    pub trigger_kind: RecipeTriggerKind,
    pub steps: Vec<AnonymizedStep>,
    pub input_keys: Vec<String>,
    pub requires_approval: bool,
    pub step_count: usize,
    pub success_rate: f64,
    pub avg_elapsed_ms: f64,
    pub privacy_tier: PrivacyTier,
}

/// Row projection matching the SQLite `v_category_immersion_score` view.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CategoryImmersionScore {
    pub category: String,
    pub session_count: u64,
    pub signal_count: u64,
    pub total_active_dwell_ms: u64,
    pub total_passive_dwell_ms: u64,
    pub total_media_play_ms: u64,
    pub avg_scroll_depth_pct: f64,
    pub total_interactions: u64,
    pub total_interruptions: u64,
    pub active_ratio: f64,
    pub immersion_score: f64,
}

fn default_derived_tier() -> PrivacyTier {
    PrivacyTier::LocalDerived
}

fn default_true() -> bool {
    true
}

impl ToolingRecipe {
    /// Converts a local personal recipe into a Tier 2 zero-PII structural pattern.
    ///
    /// Strips:
    /// - `recipe_id`, personal `name`, and `description`
    /// - raw host paths, query strings, ports, userinfo, personal subdomains, and private/local hosts
    /// - all `literal_value` payloads (replaced only with a coarse `value_shape` classification)
    /// - quoted strings, email addresses, and long numeric/token literals inside CSS/AX selectors
    pub fn to_anonymized_pattern(&self) -> AnonymizedToolingPattern {
        let generalized_host_pattern = anonymize_host_pattern(&self.target_host_pattern);
        let steps: Vec<AnonymizedStep> = self
            .steps
            .iter()
            .map(|step| AnonymizedStep {
                action_kind: step.action_kind.trim().to_ascii_lowercase(),
                generalized_selector: generalize_selector(&step.target_selector),
                param_slot: step
                    .param_key
                    .as_deref()
                    .map(sanitize_param_key)
                    .filter(|s| !s.is_empty()),
                value_shape: step.literal_value.as_deref().map(classify_value_shape),
                requires_approval: step.requires_approval,
            })
            .collect();

        let mut input_keys: Vec<String> = self
            .input_schema
            .keys()
            .map(|k| sanitize_param_key(k))
            .filter(|k| !k.is_empty())
            .collect();
        input_keys.sort();
        input_keys.dedup();

        let success_rate = if self.run_count == 0 {
            0.0
        } else {
            let bounded = self.success_count.min(self.run_count);
            ((bounded as f64 / self.run_count as f64) * 10_000.0).round() / 10_000.0
        };

        let fingerprint_source = format!(
            "{}|{}|{}|{}",
            self.category.trim().to_ascii_lowercase(),
            generalized_host_pattern,
            steps
                .iter()
                .map(|s| format!("{}:{}", s.action_kind, s.generalized_selector))
                .collect::<Vec<_>>()
                .join(">"),
            self.requires_approval
        );

        AnonymizedToolingPattern {
            pattern_fingerprint: fnv1a_64_hex(fingerprint_source.as_bytes()),
            category: self.category.trim().to_ascii_lowercase(),
            generalized_host_pattern,
            trigger_kind: self.trigger_kind,
            step_count: steps.len(),
            steps,
            input_keys,
            requires_approval: self.requires_approval,
            success_rate,
            avg_elapsed_ms: (self.avg_elapsed_ms.max(0.0) * 100.0).round() / 100.0,
            privacy_tier: PrivacyTier::AnonymizedShareable,
        }
    }
}

fn anonymize_host_pattern(raw: &str) -> String {
    let mut s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return "<unknown_host>".to_string();
    }
    if let Some(idx) = s.find("://") {
        s = s[idx + 3..].to_string();
    }
    if let Some(idx) = s.find(['/', '?', '#']) {
        s.truncate(idx);
    }
    if let Some(idx) = s.rfind('@') {
        s = s[idx + 1..].to_string();
    }
    if s.starts_with('[') {
        return "<private_host>".to_string();
    }
    if let Some(idx) = s.rfind(':') {
        s.truncate(idx);
    }

    let host = s.trim_matches('.');
    let host_no_wild = host.strip_prefix("*.").unwrap_or(host);
    if host_no_wild.is_empty()
        || host_no_wild == "localhost"
        || host_no_wild.ends_with(".local")
        || host_no_wild.ends_with(".internal")
        || host_no_wild.ends_with(".lan")
        || host_no_wild.ends_with(".home")
        || is_ipv4(host_no_wild)
        || !host_no_wild.contains('.')
    {
        return "<private_host>".to_string();
    }

    let labels: Vec<&str> = host_no_wild.split('.').filter(|p| !p.is_empty()).collect();
    if labels.len() <= 2 {
        return labels.join(".");
    }

    let last_two = format!("{}.{}", labels[labels.len() - 2], labels[labels.len() - 1]);
    let is_compound_tld = matches!(
        last_two.as_str(),
        "co.kr" | "or.kr" | "go.kr" | "ac.kr" | "co.uk" | "co.jp" | "com.au"
    );

    if is_compound_tld {
        if labels.len() == 3 {
            labels.join(".")
        } else {
            format!("*.{}", labels[labels.len() - 3..].join("."))
        }
    } else {
        format!("*.{}", labels[labels.len() - 2..].join("."))
    }
}

fn is_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| p.parse::<u8>().is_ok())
}

fn generalize_selector(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "<element>".to_string();
    }

    // Strip quoted attribute values and replace personal IDs/long digits.
    let mut out = String::with_capacity(trimmed.len());
    let mut in_quote: Option<char> = None;
    for ch in trimmed.chars() {
        match in_quote {
            Some(q) => {
                if ch == q {
                    out.push_str("<redacted>");
                    out.push(q);
                    in_quote = None;
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    out.push(ch);
                    in_quote = Some(ch);
                } else {
                    out.push(ch);
                }
            }
        }
    }

    // Replace tokens containing '@' (emails) or 4+ consecutive digits (account/order IDs).
    out.split_whitespace()
        .map(|tok| {
            if tok.contains('@') || has_long_digit_run(tok, 4) {
                "<redacted_token>".to_string()
            } else {
                tok.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn has_long_digit_run(s: &str, min_len: usize) -> bool {
    let mut run = 0usize;
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            run += 1;
            if run >= min_len {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

fn sanitize_param_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('@') || has_long_digit_run(trimmed, 4) {
        return "param".to_string();
    }
    trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn classify_value_shape(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return "empty".to_string();
    }
    if trimmed.contains('@') && trimmed.contains('.') {
        return "redacted_email".to_string();
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return "redacted_url".to_string();
    }
    if trimmed.len() >= 16 && !trimmed.contains(' ') {
        return "redacted_secret".to_string();
    }
    if trimmed
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '-' | ',' | '.' | ' '))
    {
        return "redacted_number".to_string();
    }
    "redacted_text".to_string()
}

fn fnv1a_64_hex(bytes: &[u8]) -> String {
    const OFFSET_BASIS: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x00000100000001b3;

    let mut hash = OFFSET_BASIS;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(PRIME);
    }
    format!("pat_{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_personal_recipe() -> ToolingRecipe {
        let mut input_schema = BTreeMap::new();
        input_schema.insert("receipt_amount".to_string(), "number".to_string());
        input_schema.insert("Work_Email".to_string(), "email".to_string());

        ToolingRecipe {
            recipe_id: "rcp_personal_user_99218".to_string(),
            name: "홍길동 법인카드 영수증 정산".to_string(),
            description: "내 회사 인트라넷에 매주 금요일 입력".to_string(),
            category: "Expense_Automation".to_string(),
            target_host_pattern:
                "https://alice.team-alpha.example.com/finance/2026?token=secret123".to_string(),
            trigger_kind: RecipeTriggerKind::Voice,
            steps: vec![
                RecipeStep {
                    action_kind: "Type".to_string(),
                    target_selector: "input[name=\"user_email\"] #row-88412".to_string(),
                    param_key: Some("Work_Email".to_string()),
                    literal_value: Some("alice@company.example.com".to_string()),
                    requires_approval: false,
                },
                RecipeStep {
                    action_kind: "Type".to_string(),
                    target_selector: "input[data-field='api_key']".to_string(),
                    param_key: Some("token".to_string()),
                    literal_value: Some("sk_live_verysecretvalue9999".to_string()),
                    requires_approval: false,
                },
                RecipeStep {
                    action_kind: "Click".to_string(),
                    target_selector: "button[aria-label=\"최종 제출\"]".to_string(),
                    param_key: None,
                    literal_value: None,
                    requires_approval: true,
                },
            ],
            input_schema,
            requires_approval: true,
            privacy_tier: PrivacyTier::LocalDerived,
            run_count: 10,
            success_count: 9,
            avg_elapsed_ms: 1420.567,
        }
    }

    #[test]
    fn anonymizes_recipe_and_strips_all_pii() {
        let recipe = sample_personal_recipe();
        let pattern = recipe.to_anonymized_pattern();

        assert_eq!(pattern.privacy_tier, PrivacyTier::AnonymizedShareable);
        assert!(pattern.privacy_tier.is_shareable());
        assert_eq!(pattern.category, "expense_automation");
        assert_eq!(pattern.generalized_host_pattern, "*.example.com");
        assert_eq!(pattern.step_count, 3);
        assert_eq!(pattern.success_rate, 0.9);
        assert_eq!(pattern.avg_elapsed_ms, 1420.57);
        assert_eq!(pattern.input_keys, vec!["receipt_amount", "work_email"]);
        assert!(pattern.pattern_fingerprint.starts_with("pat_"));

        // Verify serialized JSON contains zero personal/PII tokens.
        let json = serde_json::to_string(&pattern).expect("serialize anonymized pattern");
        for forbidden in [
            "rcp_personal_user_99218",
            "홍길동",
            "alice@company.example.com",
            "sk_live_verysecretvalue9999",
            "secret123",
            "team-alpha",
            "user_email",
            "88412",
            "최종 제출",
        ] {
            assert!(
                !json.contains(forbidden),
                "anonymized pattern leaked sensitive value: {forbidden} in {json}"
            );
        }

        assert_eq!(pattern.steps[0].action_kind, "type");
        assert_eq!(
            pattern.steps[0].value_shape.as_deref(),
            Some("redacted_email")
        );
        assert_eq!(
            pattern.steps[1].value_shape.as_deref(),
            Some("redacted_secret")
        );
        assert_eq!(pattern.steps[2].value_shape, None);
        assert!(pattern.steps[2].requires_approval);
    }

    #[test]
    fn masks_private_and_local_hosts() {
        for host in [
            "http://localhost:3000/admin",
            "https://expense.corp.local/form",
            "https://192.168.0.10:8443/login",
            "https://intranet.internal/hr",
            "http://[::1]:8080/test",
        ] {
            let mut recipe = sample_personal_recipe();
            recipe.target_host_pattern = host.to_string();
            let pattern = recipe.to_anonymized_pattern();
            assert_eq!(
                pattern.generalized_host_pattern, "<private_host>",
                "expected private host masking for {host}"
            );
        }
    }

    #[test]
    fn handles_zero_runs_and_compound_tlds() {
        let mut recipe = sample_personal_recipe();
        recipe.target_host_pattern = "https://shop.mall.example.co.kr/orders/12345".to_string();
        recipe.run_count = 0;
        recipe.success_count = 0;

        let pattern = recipe.to_anonymized_pattern();
        assert_eq!(pattern.generalized_host_pattern, "*.example.co.kr");
        assert_eq!(pattern.success_rate, 0.0);
    }

    #[test]
    fn round_trips_vault_contracts_via_serde_json() {
        let session = ContextSession {
            session_id: "sess_01".to_string(),
            started_at: "2026-12-15T08:00:00Z".to_string(),
            ended_at: None,
            pilot_mode: PilotMode::DualPilot,
            expert_kind: ExpertKind::Media,
            primary_category: "video_documentary".to_string(),
            active_tab_count: 4,
            privacy_tier: PrivacyTier::LocalRaw,
        };
        let encoded = serde_json::to_string(&session).expect("serialize session");
        let decoded: ContextSession = serde_json::from_str(&encoded).expect("deserialize session");
        assert_eq!(decoded, session);

        let score = CategoryImmersionScore {
            category: "video_documentary".to_string(),
            session_count: 3,
            signal_count: 12,
            total_active_dwell_ms: 900_000,
            total_passive_dwell_ms: 100_000,
            total_media_play_ms: 850_000,
            avg_scroll_depth_pct: 42.5,
            total_interactions: 15,
            total_interruptions: 0,
            active_ratio: 0.9,
            immersion_score: 79.24,
        };
        let encoded_score = serde_json::to_string(&score).expect("serialize score");
        let decoded_score: CategoryImmersionScore =
            serde_json::from_str(&encoded_score).expect("deserialize score");
        assert_eq!(decoded_score, score);
    }
}
