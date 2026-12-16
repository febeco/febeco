//! Tool schemas and their mapping onto [`BrowserBackend`].

use std::fmt::Write as _;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use febeco_contracts::{
    ActionRequest, BrowserBackend, CollabMode, CollabState, ExpertKind, FebecoError, LoadMode,
    PdfOptions, RouterMode, ScreenshotFormat, ScreenshotOptions, SnapshotResult, TabInfo,
};
use febeco_proactive::{evaluate_proactive, ScreenContext};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::time::Instant;

const NAMES: [&str; 21] = [
    "tabs",
    "navigate",
    "snapshot",
    "act",
    "read",
    "grep",
    "run",
    "screenshot",
    "tracker_block",
    "load_mode",
    "media_boost",
    "name_session",
    "request_human_help",
    "wait",
    "proactive_inspect",
    "pdf",
    "discard_tabs",
    "moe_router",
    "safety_check",
    "vault_record",
    "vault_query",
];

const ACTION_KINDS: [&str; 6] = ["click", "type", "press", "scroll", "select", "batch"];

const HELP_KINDS: [&str; 5] = ["login", "2fa", "payment", "captcha", "handover"];

const WAIT_DEFAULT_MS: u64 = 5_000;
const WAIT_MAX_MS: u64 = 30_000;
const WAIT_POLL: Duration = Duration::from_millis(150);

pub(crate) struct ToolOutput {
    pub content: Value,
    pub is_error: bool,
}

impl ToolOutput {
    fn text(text: impl Into<String>) -> Self {
        Self {
            content: json!({ "type": "text", "text": text.into() }),
            is_error: false,
        }
    }

    pub(crate) fn error(text: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::text(text)
        }
    }

    pub(crate) fn json<T: Serialize>(value: &T, ok: bool) -> Result<Self, String> {
        let text = serde_json::to_string(value).map_err(|e| e.to_string())?;
        Ok(Self {
            is_error: !ok,
            ..Self::text(text)
        })
    }
}

pub(crate) fn exists(name: &str) -> bool {
    NAMES.contains(&name)
}

pub(crate) async fn call(
    backend: &dyn BrowserBackend,
    name: &str,
    args: Value,
) -> Result<ToolOutput, String> {
    let fail = |e: FebecoError| e.to_string();
    match name {
        "tabs" => match required_str(&args, "action")? {
            "list" => ToolOutput::json(&backend.list_tabs().await.map_err(fail)?, true),
            "new" => {
                let url = optional_str(&args, "url")?;
                let agent_tab = optional_bool(&args, "agent_tab")?.unwrap_or(true);
                let tab: TabInfo = backend.new_tab(url, agent_tab).await.map_err(fail)?;
                ToolOutput::json(&tab, true)
            }
            "close" => {
                let tab_id = required_str(&args, "tab_id")?;
                backend.close_tab(tab_id).await.map_err(fail)?;
                Ok(ToolOutput::text(format!("closed tab {tab_id}")))
            }
            other => Err(format!(
                "invalid action '{other}': expected list, new or close"
            )),
        },
        "navigate" => {
            let tab_id = required_str(&args, "tab_id")?;
            let url = required_str(&args, "url")?;
            ToolOutput::json(&backend.navigate(tab_id, url).await.map_err(fail)?, true)
        }
        "snapshot" => {
            let tab_id = required_str(&args, "tab_id")?;
            // Auto-delta is on by default (empirically -99.69% tokens on repeat turns);
            // first snapshot per tab transparently falls back to full when no baseline exists.
            if optional_bool(&args, "delta")?.unwrap_or(true) {
                if let Some(compact_delta) = backend.snapshot_delta(tab_id).await.map_err(fail)? {
                    return Ok(ToolOutput::text(compact_delta));
                }
            }
            let snapshot = backend.snapshot(tab_id).await.map_err(fail)?;
            Ok(ToolOutput::text(render_snapshot(&snapshot)))
        }
        "act" => {
            let tab_id = required_str(&args, "tab_id")?;
            let action: ActionRequest =
                serde_json::from_value(args.clone()).map_err(|e| format!("invalid action: {e}"))?;
            let result = backend.act(tab_id, action).await.map_err(fail)?;
            ToolOutput::json(&result, result.ok)
        }
        "read" => {
            let tab_id = required_str(&args, "tab_id")?;
            Ok(ToolOutput::text(
                backend.read_markdown(tab_id).await.map_err(fail)?,
            ))
        }
        "grep" => {
            let tab_id = required_str(&args, "tab_id")?;
            let query = required_str(&args, "query")?;
            let matches = backend.grep_page(tab_id, query).await.map_err(fail)?;
            Ok(ToolOutput::text(if matches.is_empty() {
                "no matches".to_string()
            } else {
                matches.join("\n")
            }))
        }
        "run" => {
            let tab_id = required_str(&args, "tab_id")?;
            let js = required_str(&args, "js")?;
            let result = backend.run_script(tab_id, js).await.map_err(fail)?;
            ToolOutput::json(&result, result.ok)
        }
        "screenshot" => screenshot(backend, &args).await,
        "tracker_block" => {
            let stats = match optional_bool(&args, "enabled")? {
                Some(enabled) => backend.set_tracker_blocking(enabled).await,
                None => backend.block_stats().await,
            };
            ToolOutput::json(&stats.map_err(fail)?, true)
        }
        "load_mode" => {
            let mode = match optional_str(&args, "mode")? {
                Some(mode) => {
                    let mode: LoadMode = serde_json::from_value(json!(mode)).map_err(|_| {
                        format!("invalid mode '{mode}': expected standard or turbo")
                    })?;
                    backend.set_load_mode(mode).await
                }
                None => backend.load_mode().await,
            };
            ToolOutput::json(&json!({ "mode": mode.map_err(fail)? }), true)
        }
        "media_boost" => match optional_bool(&args, "enabled")? {
            Some(enabled) => {
                let stats = backend.set_media_boost(enabled).await.map_err(fail)?;
                ToolOutput::json(&stats, true)
            }
            None => {
                let enabled = backend.media_boost().await.map_err(fail)?;
                ToolOutput::json(&json!({ "enabled": enabled }), true)
            }
        },
        "name_session" => {
            let tab_id = required_str(&args, "tab_id")?;
            let name = required_str(&args, "name")?;
            let agent = optional_str(&args, "agent")?.unwrap_or("ai");
            let mode = match optional_str(&args, "mode")?.unwrap_or("working") {
                "working" => CollabMode::Working,
                "idle" => CollabMode::Idle,
                other => return Err(format!("invalid mode '{other}': expected working or idle")),
            };
            let state = CollabState {
                mode,
                label: format!("{agent} · {name}"),
                reason: None,
                session: Some(name.to_string()),
            };
            let state = backend.set_collab_state(tab_id, state).await;
            ToolOutput::json(&state.map_err(fail)?, true)
        }
        "request_human_help" => {
            let tab_id = required_str(&args, "tab_id")?;
            let reason = required_str(&args, "reason")?;
            let kind = optional_str(&args, "kind")?.unwrap_or("handover");
            if !HELP_KINDS.contains(&kind) {
                return Err(format!(
                    "invalid kind '{kind}': expected one of {}",
                    HELP_KINDS.join(", ")
                ));
            }
            let state = CollabState {
                mode: CollabMode::NeedsHuman,
                label: format!("확인 필요 · {kind}"),
                reason: Some(reason.to_string()),
                session: None,
            };
            let state = backend.set_collab_state(tab_id, state).await;
            ToolOutput::json(
                &json!({
                    "status": "awaiting_human",
                    "tab_id": tab_id,
                    "kind": kind,
                    "state": state.map_err(fail)?,
                    "instruction": "Stop acting on this tab, tell the user what to complete, \
                                    and continue only after they confirm.",
                }),
                true,
            )
        }
        "wait" => wait(backend, &args).await,
        "proactive_inspect" => {
            let tab_id = required_str(&args, "tab_id")?;
            let scene_hint = optional_str(&args, "scene_hint")?.map(str::to_string);
            let unread_hint = optional_u64(&args, "unread_hint")?
                .map(|n| u32::try_from(n).map_err(|_| "argument 'unread_hint' is too large"))
                .transpose()?;
            let has_video = optional_bool(&args, "has_video")?.unwrap_or(false);
            let has_form = optional_bool(&args, "has_form")?.unwrap_or(false);
            let tab = backend
                .list_tabs()
                .await
                .map_err(fail)?
                .into_iter()
                .find(|t| t.id == tab_id)
                .ok_or_else(|| fail(FebecoError::TabNotFound(tab_id.to_string())))?;
            let context = ScreenContext {
                url: tab.url,
                title: tab.title,
                scene_hint,
                unread_hint,
                has_video,
                has_form,
            };
            let suggestion = evaluate_proactive(&context);
            ToolOutput::json(
                &json!({
                    "tab_id": tab_id,
                    "url": context.url,
                    "title": context.title,
                    "suggestion": suggestion,
                }),
                true,
            )
        }
        "pdf" => {
            let tab_id = required_str(&args, "tab_id")?;
            let defaults = PdfOptions {
                landscape: false,
                print_background: true,
            };
            let opts = PdfOptions {
                landscape: optional_bool(&args, "landscape")?.unwrap_or(defaults.landscape),
                print_background: optional_bool(&args, "print_background")?
                    .unwrap_or(defaults.print_background),
            };
            let pdf = backend.print_pdf(tab_id, opts).await.map_err(fail)?;
            Ok(ToolOutput {
                content: json!({
                    "type": "resource",
                    "resource": {
                        "uri": format!("febeco://tabs/{tab_id}/page.pdf"),
                        "mimeType": "application/pdf",
                        "blob": STANDARD.encode(pdf),
                    },
                }),
                is_error: false,
            })
        }
        "discard_tabs" => {
            let keep = string_list(&args, "keep_tab_ids")?;
            let report = backend.discard_inactive_tabs(&keep).await;
            ToolOutput::json(&report.map_err(fail)?, true)
        }
        "moe_router" => moe_router(backend, &args).await,
        other => Err(format!("unknown tool: {other}")),
    }
}

async fn moe_router(backend: &dyn BrowserBackend, args: &Value) -> Result<ToolOutput, String> {
    let fail = |e: FebecoError| e.to_string();
    let parsed_mode = match optional_str(args, "mode")? {
        Some(mode) => Some(
            serde_json::from_value::<RouterMode>(json!(mode))
                .map_err(|_| format!("invalid mode '{mode}': expected auto_moe or pure_locked"))?,
        ),
        None => None,
    };
    let tab_id = optional_str(args, "tab_id")?;
    let expert = optional_str(args, "expert")?;
    let tab_expert = match (tab_id, expert) {
        (Some(tab_id), Some(expert)) => {
            let parsed_expert =
                serde_json::from_value::<ExpertKind>(json!(expert)).map_err(|_| {
                    format!(
                        "invalid expert '{expert}': expected pure, media, social or agent_turbo"
                    )
                })?;
            Some((tab_id, parsed_expert))
        }
        (None, Some(_)) => return Err("argument 'expert' requires 'tab_id'".into()),
        (Some(_), None) => return Err("argument 'tab_id' requires 'expert'".into()),
        (None, None) => None,
    };

    let mode = match parsed_mode {
        Some(mode) => backend.set_router_mode(mode).await.map_err(fail)?,
        None => backend.router_mode().await.map_err(fail)?,
    };

    if let Some((tab_id, expert)) = tab_expert {
        let applied = backend
            .apply_tab_expert(tab_id, expert)
            .await
            .map_err(fail)?;
        return ToolOutput::json(
            &json!({
                "mode": mode,
                "tab_id": tab_id,
                "expert": applied,
                "badge_label": applied.badge_label(),
            }),
            true,
        );
    }

    ToolOutput::json(&json!({ "mode": mode }), true)
}

async fn screenshot(backend: &dyn BrowserBackend, args: &Value) -> Result<ToolOutput, String> {
    let tab_id = required_str(args, "tab_id")?;
    // Empirically optimal CDP default: WebP q=80 (-71% bytes, -19% latency vs PNG).
    let mut opts = ScreenshotOptions {
        format: ScreenshotFormat::Webp,
        quality: 80,
        ..ScreenshotOptions::default()
    };
    if let Some(format) = optional_str(args, "format")? {
        opts.format = serde_json::from_value::<ScreenshotFormat>(json!(format))
            .map_err(|_| format!("invalid format '{format}': expected webp, jpeg or png"))?;
    }
    if let Some(quality) = optional_u64(args, "quality")? {
        opts.quality = u8::try_from(quality)
            .ok()
            .filter(|q| (1..=100).contains(q))
            .ok_or("argument 'quality' must be between 1 and 100")?;
    }
    if let Some(width) = optional_u64(args, "max_width")? {
        let width = u32::try_from(width)
            .ok()
            .filter(|w| *w > 0)
            .ok_or("argument 'max_width' must be a positive 32-bit integer")?;
        opts.max_width = Some(width);
    }
    opts.skip_if_unchanged = optional_bool(args, "skip_if_unchanged")?.unwrap_or(false);

    let shot = backend
        .screenshot_with_options(tab_id, opts)
        .await
        .map_err(|e| e.to_string())?;
    if shot.unchanged {
        return ToolOutput::json(&json!({ "unchanged": true }), true);
    }
    Ok(ToolOutput {
        content: json!({
            "type": "image",
            "data": STANDARD.encode(shot.bytes),
            "mimeType": shot.mime_type,
        }),
        is_error: false,
    })
}

/// Polls until the text or the selector shows up. A timeout is an `isError` result.
async fn wait(backend: &dyn BrowserBackend, args: &Value) -> Result<ToolOutput, String> {
    let tab_id = required_str(args, "tab_id")?;
    let text = optional_str(args, "text")?.filter(|s| !s.is_empty());
    let selector = optional_str(args, "selector")?.filter(|s| !s.is_empty());
    if text.is_none() && selector.is_none() {
        return Err("wait needs a non-empty 'text' or 'selector'".into());
    }
    let timeout_ms = optional_u64(args, "timeout_ms")?
        .unwrap_or(WAIT_DEFAULT_MS)
        .min(WAIT_MAX_MS);
    let script = selector.map(|s| format!("Boolean(document.querySelector({}))", json!(s)));
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);

    loop {
        if let Some(query) = text {
            let hits = backend.grep_page(tab_id, query).await;
            if !hits.map_err(|e| e.to_string())?.is_empty() {
                return ToolOutput::json(&json!({ "matched": true, "by": "text" }), true);
            }
        }
        if let Some(script) = &script {
            let result = backend.run_script(tab_id, script).await;
            let result = result.map_err(|e| e.to_string())?;
            // An invalid selector throws; polling it again cannot succeed.
            if !result.ok {
                return ToolOutput::json(&result, false);
            }
            if result.value.as_bool() == Some(true) {
                return ToolOutput::json(&json!({ "matched": true, "by": "selector" }), true);
            }
        }
        if Instant::now() >= deadline {
            return ToolOutput::json(
                &json!({ "matched": false, "timeout_ms": timeout_ms }),
                false,
            );
        }
        tokio::time::sleep(WAIT_POLL).await;
    }
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    optional_str(args, key)?.ok_or_else(|| format!("missing required argument '{key}'"))
}

fn optional_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("argument '{key}' must be a string")),
    }
}

fn optional_bool(args: &Value, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("argument '{key}' must be a boolean")),
    }
}

fn optional_u64(args: &Value, key: &str) -> Result<Option<u64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("argument '{key}' must be a non-negative integer")),
    }
}

/// A missing list is empty. A malformed one is an error, never silently empty.
fn string_list(args: &Value, key: &str) -> Result<Vec<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|_| format!("argument '{key}' must be an array of strings")),
    }
}

/// One line per node: far fewer tokens than the raw JSON.
/// Strings are quoted and escaped so page text cannot forge extra lines.
fn render_snapshot(snapshot: &SnapshotResult) -> String {
    let mut out = format!(
        "tab: {}\nurl: {:?}\ntitle: {:?}\nnodes: {} ({} ms)\n",
        snapshot.tab_id,
        snapshot.url,
        snapshot.title,
        snapshot.nodes.len(),
        snapshot.elapsed_ms
    );
    for node in &snapshot.nodes {
        let _ = write!(out, "[ref={}] {} {:?}", node.ref_id, node.role, node.name);
        if let Some(value) = &node.value {
            let _ = write!(out, " value={value:?}");
        }
        if node.focused {
            out.push_str(" (focused)");
        }
        out.push('\n');
    }
    out
}

pub(crate) fn definitions() -> Vec<Value> {
    let tab_id = json!({ "type": "string", "description": "Tab id from the tabs tool" });
    let string = |description: &str| json!({ "type": "string", "description": description });
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": description,
            "inputSchema": { "type": "object", "properties": properties, "required": required },
        })
    };
    let action_properties = json!({
        "kind": { "type": "string", "enum": ACTION_KINDS },
        "ref_id": string("Element ref from snapshot (click, type, select)"),
        "text": string("Text to type (type)"),
        "clear_first": { "type": "boolean", "description": "Clear the field before typing (type)" },
        "key": string("Key name such as Enter or Tab (press)"),
        "delta_y": { "type": "integer", "description": "Pixels, positive scrolls down (scroll)" },
        "value": string("Option value (select)"),
    });
    let mut act_properties = action_properties.clone();
    act_properties["tab_id"] = tab_id.clone();
    act_properties["actions"] = json!({
        "type": "array",
        "description": "Actions run in order (batch)",
        "items": { "type": "object", "properties": action_properties, "required": ["kind"] },
    });

    let mut definitions = vec![
        tool(
            "tabs",
            "List, open or close browser tabs.",
            json!({
                "action": { "type": "string", "enum": ["list", "new", "close"] },
                "tab_id": string("Tab to close (close)"),
                "url": string("Initial URL (new)"),
                "agent_tab": { "type": "boolean", "description": "Isolated agent tab (new), default true" },
            }),
            &["action"],
        ),
        tool(
            "navigate",
            "Load a URL in a tab.",
            json!({ "tab_id": tab_id, "url": string("URL to load") }),
            &["tab_id", "url"],
        ),
        tool(
            "snapshot",
            "Accessibility snapshot of the page with element refs. Auto-returns a compact backendDOMNodeId delta on repeat calls (set delta=false for a full snapshot).",
            json!({
                "tab_id": tab_id,
                "delta": { "type": "boolean", "description": "Default true: return only backendDOMNodeId-keyed changes since the last snapshot (auto-full on first call); set false to force a full snapshot" },
            }),
            &["tab_id"],
        ),
        tool(
            "act",
            "Click, type, press, scroll, select or batch. Returns a diff of what changed; verify it.",
            act_properties,
            &["tab_id", "kind"],
        ),
        tool(
            "read",
            "Read the page as Markdown.",
            json!({ "tab_id": tab_id }),
            &["tab_id"],
        ),
        tool(
            "grep",
            "Search the page text and return matching lines.",
            json!({ "tab_id": tab_id, "query": string("Text to search for") }),
            &["tab_id", "query"],
        ),
        tool(
            "run",
            "Run JavaScript in the page and return its value.",
            json!({ "tab_id": tab_id, "js": string("JavaScript source") }),
            &["tab_id", "js"],
        ),
        tool(
            "screenshot",
            "Screenshot of the tab, WebP (q=80) by default for lowest latency and token cost. Use skip_if_unchanged=true or max_width to save further.",
            json!({
                "tab_id": tab_id,
                "format": { "type": "string", "enum": ["webp", "jpeg", "png"] },
                "quality": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Lossy quality, default 80" },
                "max_width": { "type": "integer", "minimum": 1, "description": "Downscale to at most this width in pixels" },
                "skip_if_unchanged": { "type": "boolean", "description": "Return {\"unchanged\":true} instead of an identical frame" },
            }),
            &["tab_id"],
        ),
        tool(
            "tracker_block",
            "Turn tracker blocking on or off; omit 'enabled' to read the block stats.",
            json!({ "enabled": { "type": "boolean" } }),
            &[],
        ),
        tool(
            "load_mode",
            "Set the page load mode: turbo for fast data extraction, standard for visual checks. \
             Omit 'mode' to read the current one.",
            json!({ "mode": { "type": "string", "enum": ["standard", "turbo"] } }),
            &[],
        ),
        tool(
            "media_boost",
            "Toggle Naver/YouTube ad & telemetry blocking (off by default = vanilla Chrome). \
             Preserves video playback streams. Omit 'enabled' to read the current toggle.",
            json!({ "enabled": { "type": "boolean" } }),
            &[],
        ),
        tool(
            "name_session",
            "Name your task and show on the tab's Febeco badge that an AI is working there. \
             Use mode 'idle' when done.",
            json!({
                "tab_id": tab_id,
                "name": string("Short task name, without personal data"),
                "agent": string("Agent name such as claude or codex, default ai"),
                "mode": { "type": "string", "enum": ["working", "idle"], "description": "Default working" },
            }),
            &["tab_id", "name"],
        ),
        tool(
            "request_human_help",
            "Ask the user to take over for a login, 2FA, payment, CAPTCHA or other manual step. \
             Marks the tab's badge; stop acting on the tab until the user confirms.",
            json!({
                "tab_id": tab_id,
                "reason": string("What the user needs to do"),
                "kind": { "type": "string", "enum": HELP_KINDS, "description": "Default handover" },
            }),
            &["tab_id", "reason"],
        ),
        tool(
            "wait",
            "Wait until text or a CSS selector appears; give at least one. Errors on timeout.",
            json!({
                "tab_id": tab_id,
                "text": string("Text to wait for"),
                "selector": string("CSS selector to wait for"),
                "timeout_ms": { "type": "integer", "minimum": 0, "description": "Default 5000, at most 30000" },
            }),
            &["tab_id"],
        ),
        tool(
            "proactive_inspect",
            "Suggest a next action for the tab (mail reply, invoice summary, video summary, form fill). \
             A null suggestion means none applies.",
            json!({
                "tab_id": tab_id,
                "scene_hint": string("mail_inbox, invoice_table, video_player or form_page"),
                "unread_hint": { "type": "integer", "minimum": 0, "description": "Unread mail count" },
                "has_video": { "type": "boolean" },
                "has_form": { "type": "boolean" },
            }),
            &["tab_id"],
        ),
        tool(
            "pdf",
            "Print the tab to PDF, returned as an embedded resource.",
            json!({
                "tab_id": tab_id,
                "landscape": { "type": "boolean", "description": "Default false" },
                "print_background": { "type": "boolean", "description": "Default true" },
            }),
            &["tab_id"],
        ),
        tool(
            "discard_tabs",
            "Free memory by discarding inactive tabs. A discarded tab reloads when next used, \
             losing unsaved page state.",
            json!({
                "keep_tab_ids": { "type": "array", "items": { "type": "string" }, "description": "Tabs to leave alone" },
            }),
            &[],
        ),
        tool(
            "moe_router",
            "Query or set the MoE router mode (auto_moe or pure_locked), and optionally apply a \
             specific expert (pure, media, social, agent_turbo) to a tab.",
            json!({
                "mode": {
                    "type": "string",
                    "enum": ["auto_moe", "pure_locked"],
                    "description": "Global router mode; omit to read the current mode"
                },
                "tab_id": tab_id,
                "expert": {
                    "type": "string",
                    "enum": ["pure", "media", "social", "agent_turbo"],
                    "description": "Expert profile to apply to tab_id (requires tab_id)"
                },
            }),
            &[],
        ),
    ];
    definitions.extend(crate::vault_tools::definitions());
    definitions
}
