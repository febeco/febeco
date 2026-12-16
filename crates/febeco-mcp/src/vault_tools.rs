//! Local tools that need no browser: the Action Firewall and the Context Vault.

use std::sync::{Mutex, MutexGuard};

use febeco_safety::{ActionContext, ActionFirewall, ApprovalGate, RiskLevel};
use febeco_vault::{
    AttentionSignal, ContextSession, DelegationEvent, EpisodeKind, EpisodeQuery, NewEpisode,
    PrivacyTier, TasteTransition, ToolingRecipe, Vault,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use crate::tools::ToolOutput;

pub(crate) const NAMES: [&str; 3] = ["safety_check", "vault_record", "vault_query"];

const RECORD_KINDS: [&str; 8] = [
    "episode",
    "session",
    "end_session",
    "transition",
    "attention",
    "delegation",
    "recipe",
    "recipe_run",
];

const QUERY_KINDS: [&str; 8] = [
    "episodes",
    "episode",
    "session",
    "delegations",
    "recipes",
    "immersion",
    "shareable_export",
    "stats",
];

/// Firewall, approval tickets and vault shared by every MCP request.
pub(crate) struct LocalState {
    pub firewall: ActionFirewall,
    pub gate: Mutex<ApprovalGate>,
    pub vault: Mutex<Vault>,
}

impl LocalState {
    pub fn new(vault: Vault) -> Self {
        Self {
            firewall: ActionFirewall::default(),
            gate: Mutex::new(ApprovalGate::default()),
            vault: Mutex::new(vault),
        }
    }

    fn vault(&self) -> MutexGuard<'_, Vault> {
        // A panic while holding the lock leaves plain data behind; keep serving.
        self.vault.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn gate(&self) -> MutexGuard<'_, ApprovalGate> {
        self.gate.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub(crate) fn handles(name: &str) -> bool {
    NAMES.contains(&name)
}

pub(crate) fn call(state: &LocalState, name: &str, args: &Value) -> Result<ToolOutput, String> {
    match name {
        "safety_check" => safety_check(state, args),
        "vault_record" => vault_record(state, args),
        "vault_query" => vault_query(state, args),
        other => Err(format!("unknown tool: {other}")),
    }
}

fn opt_string(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("argument '{key}' must be a string")),
    }
}

fn parse<T: DeserializeOwned>(value: &Value, what: &str) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|e| format!("invalid {what}: {e}"))
}

fn safety_check(state: &LocalState, args: &Value) -> Result<ToolOutput, String> {
    let ctx = ActionContext {
        url: opt_string(args, "url")?,
        action: opt_string(args, "action")?,
        target: opt_string(args, "target")?,
        text: opt_string(args, "text")?,
        field_type: opt_string(args, "field_type")?,
    };
    if ctx == ActionContext::default() {
        return Err("safety_check needs at least one of url, action, target or text".into());
    }
    let request_approval = match args.get("request_approval") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("argument 'request_approval' must be a boolean".into()),
    };

    let verdict = state.firewall.classify(&ctx);
    let ticket = if request_approval && verdict.level == RiskLevel::RequireApproval {
        state
            .gate()
            .request(&ctx, &verdict)
            .map_err(|e| e.to_string())?
    } else {
        None
    };
    let instruction = match verdict.level {
        RiskLevel::Safe => "Allowed. Proceed with the action.",
        RiskLevel::RequireApproval => {
            "Do not perform this action yet. Call request_human_help on the tab with the \
             summary, wait for the user to approve the ticket, and only then continue."
        }
        RiskLevel::Block => {
            "Blocked. Never perform this action; tell the user why and let them do it \
             themselves if they want to."
        }
    };

    if verdict.level > RiskLevel::Safe {
        // Firewall decisions become local Tier 0 episodes (masked data only).
        let _ = state.vault().record_episode(NewEpisode {
            kind: EpisodeKind::FirewallDecision,
            title: format!("firewall: {}", level_name(verdict.level)),
            content: verdict.summary(),
            tags: verdict
                .categories
                .iter()
                .map(|c| json!(c).as_str().unwrap_or_default().to_string())
                .chain(std::iter::once("firewall".to_string()))
                .collect(),
            url: verdict.masked_url.clone(),
            privacy_tier: Some(PrivacyTier::LocalRaw),
            ..Default::default()
        });
    }

    ToolOutput::json(
        &json!({
            "allowed": verdict.level == RiskLevel::Safe,
            "level": verdict.level,
            "summary": verdict.summary(),
            "verdict": verdict,
            "firewall_decision": verdict.initial_decision(),
            "approval": ticket,
            "instruction": instruction,
        }),
        true,
    )
}

fn level_name(level: RiskLevel) -> &'static str {
    match level {
        RiskLevel::Safe => "safe",
        RiskLevel::RequireApproval => "approval required",
        RiskLevel::Block => "blocked",
    }
}

fn vault_record(state: &LocalState, args: &Value) -> Result<ToolOutput, String> {
    let kind = opt_string(args, "kind")?.ok_or("missing required argument 'kind'")?;
    let record = match args.get("record") {
        Some(r @ Value::Object(_)) => r,
        None | Some(Value::Null) => return Err("missing required argument 'record'".into()),
        Some(_) => return Err("argument 'record' must be an object".into()),
    };
    let mut vault = state.vault();
    let fail = |e: febeco_vault::VaultError| e.to_string();
    let stored = match kind.as_str() {
        "episode" => {
            let ep = vault
                .record_episode(parse::<NewEpisode>(record, "episode")?)
                .map_err(fail)?;
            json!(ep)
        }
        "session" => {
            let s: ContextSession = parse(record, "session")?;
            let id = s.session_id.clone();
            vault.start_session(s).map_err(fail)?;
            json!(vault.session(&id))
        }
        "end_session" => {
            let id = opt_string(record, "session_id")?.ok_or("record.session_id is required")?;
            let ended_at = opt_string(record, "ended_at")?;
            vault.end_session(&id, ended_at.as_deref()).map_err(fail)?;
            json!(vault.session(&id))
        }
        "transition" => {
            vault
                .record_transition(parse::<TasteTransition>(record, "transition")?)
                .map_err(fail)?;
            json!(vault.data().taste_transitions.last())
        }
        "attention" => {
            vault
                .record_attention(parse::<AttentionSignal>(record, "attention signal")?)
                .map_err(fail)?;
            json!(vault.data().attention_signals.last())
        }
        "delegation" => {
            vault
                .record_delegation(parse::<DelegationEvent>(record, "delegation event")?)
                .map_err(fail)?;
            json!(vault.data().delegation_events.last())
        }
        "recipe" => {
            let rec = vault
                .upsert_recipe(parse::<ToolingRecipe>(record, "recipe")?)
                .map_err(fail)?;
            json!(rec)
        }
        "recipe_run" => {
            let id = opt_string(record, "recipe_id")?.ok_or("record.recipe_id is required")?;
            let success = record
                .get("success")
                .and_then(Value::as_bool)
                .ok_or("record.success must be a boolean")?;
            let elapsed_ms = match record.get("elapsed_ms") {
                None | Some(Value::Null) => 0,
                Some(v) => v
                    .as_u64()
                    .ok_or("record.elapsed_ms must be a non-negative integer")?,
            };
            json!(vault
                .record_recipe_run(&id, success, elapsed_ms)
                .map_err(fail)?)
        }
        other => {
            return Err(format!(
                "invalid kind '{other}': expected one of {}",
                RECORD_KINDS.join(", ")
            ))
        }
    };
    ToolOutput::json(&json!({ "recorded": kind, "stored": stored }), true)
}

fn vault_query(state: &LocalState, args: &Value) -> Result<ToolOutput, String> {
    let kind = opt_string(args, "kind")?.unwrap_or_else(|| "episodes".into());
    let vault = state.vault();
    let result = match kind.as_str() {
        "episodes" => {
            // `kind` selects the query type here; the episode kind is `episode_kind`.
            let mut fields = args.clone();
            if let Some(map) = fields.as_object_mut() {
                map.remove("kind");
                map.remove("episode_kind");
            }
            let mut query: EpisodeQuery = parse(&fields, "episode query")?;
            if let Some(k) = opt_string(args, "episode_kind")? {
                query.kind = Some(parse(&json!(k), "episode_kind")?);
            }
            let hits = vault.search_episodes(&query);
            json!({ "count": hits.len(), "hits": hits })
        }
        "episode" => {
            let id =
                opt_string(args, "episode_id")?.ok_or("missing required argument 'episode_id'")?;
            json!(vault
                .episode(&id)
                .ok_or_else(|| format!("episode {id} not found"))?)
        }
        "session" => {
            let id =
                opt_string(args, "session_id")?.ok_or("missing required argument 'session_id'")?;
            let session = vault
                .session(&id)
                .ok_or_else(|| format!("session {id} not found"))?;
            json!({
                "session": session,
                "transitions": vault.transitions_for_session(&id),
                "delegations": vault.delegations_for_session(&id),
            })
        }
        "delegations" => {
            let events: Vec<&DelegationEvent> = match opt_string(args, "session_id")? {
                Some(id) => vault.delegations_for_session(&id),
                None => vault.data().delegation_events.iter().collect(),
            };
            json!({ "count": events.len(), "delegations": events })
        }
        "recipes" => {
            let recipes: Vec<_> = vault.data().tooling_recipes.values().collect();
            json!({ "count": recipes.len(), "recipes": recipes })
        }
        "immersion" => json!({ "scores": vault.category_immersion_scores() }),
        "shareable_export" => {
            let min_runs = match args.get("min_runs") {
                None | Some(Value::Null) => 1,
                Some(v) => v
                    .as_u64()
                    .ok_or("argument 'min_runs' must be a non-negative integer")?,
            };
            json!(vault.export_shareable(min_runs))
        }
        "stats" => json!(vault.stats()),
        other => {
            return Err(format!(
                "invalid kind '{other}': expected one of {}",
                QUERY_KINDS.join(", ")
            ))
        }
    };
    ToolOutput::json(&result, true)
}

pub(crate) fn definitions() -> Vec<Value> {
    let string = |description: &str| json!({ "type": "string", "description": description });
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": description,
            "inputSchema": { "type": "object", "properties": properties, "required": required },
        })
    };
    vec![
        tool(
            "safety_check",
            "Action Firewall: classify an action before doing it (safe, require_approval or \
             block). Call it before payments, transfers, password/OTP entry, sending mail, \
             posting, deploying, deleting, or any change on bank/payment/government sites. \
             Returns a masked verdict and, when approval is needed, a pending ticket.",
            json!({
                "url": string("Page URL, or the navigation target"),
                "action": string("navigate, click, type, press, submit, send_email, deploy, ..."),
                "target": string("Label or name of the element acted on"),
                "text": string("Text that will be typed or sent (masked in the reply)"),
                "field_type": string("Input type or autocomplete hint, e.g. password, one-time-code, cc-number"),
                "request_approval": { "type": "boolean", "description": "Open an approval ticket when needed, default true" },
            }),
            &[],
        ),
        tool(
            "vault_record",
            "Write to the local Context Vault (never leaves the device). PII and secrets are \
             masked automatically. Kinds: episode (memory note), session, end_session, \
             transition, attention, delegation, recipe, recipe_run.",
            json!({
                "kind": { "type": "string", "enum": RECORD_KINDS },
                "record": {
                    "type": "object",
                    "description": "Fields of the record. episode: {title, content?, tags?, url?, session_id?, kind?, privacy_tier?}"
                },
            }),
            &["kind", "record"],
        ),
        tool(
            "vault_query",
            "Read the local Context Vault: search episodic memory (default), or fetch an \
             episode, a session, delegations, recipes, category immersion scores, the opt-in \
             zero-PII shareable recipe export, or stats.",
            json!({
                "kind": { "type": "string", "enum": QUERY_KINDS, "description": "Default episodes" },
                "text": string("Search terms (episodes)"),
                "tags": { "type": "array", "items": { "type": "string" }, "description": "All must match (episodes)" },
                "session_id": string("Filter or select a session"),
                "episode_kind": { "type": "string", "enum": ["note", "page_visit", "observation", "delegation", "recipe_run", "firewall_decision"] },
                "host": string("Host suffix filter (episodes)"),
                "since": string("RFC 3339 lower bound (episodes)"),
                "until": string("RFC 3339 upper bound (episodes)"),
                "min_tier": { "type": "string", "enum": ["local_raw", "local_derived", "anonymized_shareable"] },
                "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Default 20" },
                "episode_id": string("Episode to fetch (episode)"),
                "min_runs": { "type": "integer", "minimum": 0, "description": "Minimum runs to export a recipe (shareable_export), default 1" },
            }),
            &[],
        ),
    ]
}
