//! `CdpEngine`: the `BrowserBackend` implementation.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine as _;
use febeco_contracts::{
    ActionRequest, ActionResult, BlockStats, BrowserBackend, CollabState, DiffSummary,
    DiscardReport, ExpertKind, FebecoError, FebecoResult, LoadMode, PdfOptions, RouterMode,
    RunScriptResult, ScreenshotOptions, ScreenshotResult, SnapshotNode, SnapshotResult, TabInfo,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;
use tokio::sync::{Mutex, OwnedRwLockReadGuard, RwLock};

use crate::cdp::CdpConnection;
use crate::snapshot::{clean, compress_ax_tree, RawNode, RefTable};
use crate::{blocklist, diff, http, input, screenshot, scripts};

const SCRIPT_TIMEOUT: Duration = Duration::from_secs(30);
const LOAD_TIMEOUT: Duration = Duration::from_secs(15);
const SETTLE: Duration = Duration::from_millis(150);
const MAX_BATCH_DEPTH: usize = 4;
const MAX_GREP_LINES: usize = 200;

#[derive(Debug, Clone, Deserialize)]
struct Target {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(rename = "webSocketDebuggerUrl")]
    ws_url: Option<String>,
}

impl Target {
    fn is_page(&self) -> bool {
        self.kind == "page" && !self.url.starts_with("devtools://")
    }

    fn into_info(self, is_agent_tab: bool, active: bool) -> TabInfo {
        TabInfo {
            id: self.id,
            title: self.title,
            url: self.url,
            is_agent_tab,
            active,
        }
    }
}

#[derive(Default)]
struct PageCache {
    refs: RefTable,
    nodes: Option<Vec<SnapshotNode>>,
    url: String,
    /// Main-frame loader id of the document the refs belong to.
    loader_id: String,
}

struct Tab {
    id: String,
    agent: bool,
    conn: Mutex<Option<Arc<CdpConnection>>>,
    /// Held for the whole of an operation so actions on a tab never interleave.
    cache: Mutex<PageCache>,
    /// Read-held by every operation using the page; `discard_inactive_tabs`
    /// only freezes a tab it can write-lock.
    busy: Arc<RwLock<()>>,
    /// Set while the engine has the page frozen.
    frozen: AtomicBool,
    /// Hash of the last frame from `screenshot_with_options`. Also held during
    /// captures, which would otherwise stop each other's screencast.
    frame: Mutex<Option<u64>>,
    /// Expert pinned by `apply_tab_expert`; replaces the engine-wide settings for
    /// this tab.
    expert: std::sync::Mutex<Option<ExpertKind>>,
    /// Latest Dual-Pilot collab state so the AI glow persists across navigations.
    collab: std::sync::Mutex<Option<CollabState>>,
}

impl Tab {
    fn new(id: &str, agent: bool) -> Arc<Self> {
        Arc::new(Self {
            id: id.to_string(),
            agent,
            conn: Mutex::new(None),
            cache: Mutex::new(PageCache::default()),
            busy: Arc::default(),
            frozen: AtomicBool::new(false),
            frame: Mutex::new(None),
            expert: std::sync::Mutex::new(None),
            collab: std::sync::Mutex::new(None),
        })
    }

    fn expert(&self) -> Option<ExpertKind> {
        *self.expert.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_expert(&self, expert: Option<ExpertKind>) {
        *self.expert.lock().unwrap_or_else(|e| e.into_inner()) = expert;
    }

    fn collab(&self) -> Option<CollabState> {
        self.collab
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_collab(&self, state: Option<CollabState>) {
        *self.collab.lock().unwrap_or_else(|e| e.into_inner()) = state;
    }
}

/// What a tab's CDP session should carry for its settings.
#[derive(Debug, PartialEq)]
struct TabPlan {
    urls: Vec<String>,
    /// Register the YouTube media boost script for new documents.
    boost_script: bool,
    /// Source registered for new documents (and run in the current one).
    expert_script: Option<String>,
}

fn expert_label_js(expert: ExpertKind) -> String {
    format!("window.__FEBECO_EXPERT__ = '{}';", expert.badge_label())
}

/// The session plan for a tab pinned to `expert`. `Pure` carries no block list
/// and no registered script.
fn expert_plan(expert: ExpertKind, trackers: bool) -> TabPlan {
    let expert_script = match expert {
        ExpertKind::Pure => None,
        ExpertKind::Social => Some(format!(
            "{}\n{}",
            expert_label_js(expert),
            scripts::SOCIAL_VIDEO_MEMORY_GUARD_JS
        )),
        ExpertKind::Media | ExpertKind::AgentTurbo => Some(expert_label_js(expert)),
    };
    TabPlan {
        urls: blocklist::expert_blocked_urls(expert, trackers),
        boost_script: expert == ExpertKind::Media,
        expert_script,
    }
}

/// Browser backend speaking CDP to an already running Chrome.
///
/// Only tabs created with `agent_tab = true` are flagged as agent tabs, and only
/// those get tracker blocking, focus emulation and dialog auto-dismissal. The
/// user's own tabs are attached to on demand and otherwise left alone.
pub struct CdpEngine {
    port: u16,
    tabs: Mutex<HashMap<String, Arc<Tab>>>,
    blocking: AtomicBool,
    turbo: AtomicBool,
    media_boost: AtomicBool,
    pure_locked: AtomicBool,
    blocked: Arc<AtomicU64>,
}

fn protocol(context: &str, e: impl std::fmt::Display) -> FebecoError {
    FebecoError::Protocol(format!("{context}: {e}"))
}

/// Message of a thrown exception in a `Runtime.*` reply.
fn exception_message(reply: &Value) -> Option<String> {
    let details = reply.get("exceptionDetails")?;
    let text = details["exception"]["description"]
        .as_str()
        .or_else(|| details["exception"]["value"].as_str())
        .or_else(|| details["text"].as_str())
        .unwrap_or("script failed");
    Some(text.to_string())
}

async fn evaluate(conn: &CdpConnection, expression: &str) -> FebecoResult<Value> {
    let mut reply = conn
        .call(
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true, "awaitPromise": true }),
        )
        .await?;
    if let Some(message) = exception_message(&reply) {
        return Err(FebecoError::Cdp(message));
    }
    Ok(reply["result"]["value"].take())
}

fn decode_data(method: &str, reply: &Value) -> FebecoResult<Vec<u8>> {
    let data = reply["data"]
        .as_str()
        .ok_or_else(|| protocol(method, "no data"))?;
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| protocol(method, e))
}

/// `Page.captureScreenshot` that also works on idle background tabs.
async fn capture(conn: &CdpConnection, params: Value) -> FebecoResult<Vec<u8>> {
    // Idle background tabs stop producing frames, which would hang the
    // capture. A running screencast (frames unused) keeps them coming.
    conn.call(
        "Page.startScreencast",
        json!({ "format": "jpeg", "quality": 1, "maxWidth": 16, "maxHeight": 16 }),
    )
    .await?;
    let reply = conn.call("Page.captureScreenshot", params).await;
    let _ = conn.call("Page.stopScreencast", json!({})).await;
    decode_data("Page.captureScreenshot", &reply?)
}

async fn set_focus_emulation(conn: &CdpConnection, enabled: bool) -> FebecoResult<()> {
    let params = json!({ "enabled": enabled });
    conn.call("Emulation.setFocusEmulationEnabled", params)
        .await?;
    Ok(())
}

async fn set_lifecycle(conn: &CdpConnection, state: &str) -> FebecoResult<()> {
    let params = json!({ "state": state });
    conn.call("Page.setWebLifecycleState", params).await?;
    Ok(())
}

/// Current main-frame (url, loader id).
async fn frame_info(conn: &CdpConnection) -> FebecoResult<(String, String)> {
    let tree = conn.call("Page.getFrameTree", json!({})).await?;
    let frame = &tree["frameTree"]["frame"];
    let mut url = frame["url"].as_str().unwrap_or("").to_string();
    url.push_str(frame["urlFragment"].as_str().unwrap_or(""));
    Ok((url, frame["loaderId"].as_str().unwrap_or("").to_string()))
}

/// Early readiness test (Turbo, media boost): the main document is parsed,
/// subresources may still be loading. The `readyState` check rejects a late event
/// of the previous document, which an early return leaves loading.
async fn wait_parsed(conn: &CdpConnection, events: &mut Receiver<String>) {
    loop {
        match events.recv().await {
            Ok(method)
                if method == "Page.domContentEventFired" || method == "Page.loadEventFired" => {}
            Ok(_) => continue,
            // The event may be among the dropped ones; ask the document instead.
            Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => break,
        }
        if let Ok(state) = evaluate(conn, "document.readyState").await {
            if state != "loading" {
                break;
            }
        }
    }
}

/// Polls until the document has loaded; gives up quietly after `LOAD_TIMEOUT`.
async fn wait_ready(conn: &CdpConnection) {
    let deadline = Instant::now() + LOAD_TIMEOUT;
    while Instant::now() < deadline && !conn.is_closed() {
        // Fails transiently while the execution context is being replaced.
        if let Ok(state) = evaluate(conn, "document.readyState").await {
            if state == "complete" {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn dom_snapshot(conn: &CdpConnection) -> FebecoResult<Vec<RawNode>> {
    const GROUP: &str = "febeco-snapshot";
    let array = conn
        .call(
            "Runtime.evaluate",
            json!({ "expression": scripts::DOM_COLLECT, "objectGroup": GROUP }),
        )
        .await?;
    let array_id = array["result"]["objectId"]
        .as_str()
        .ok_or_else(|| FebecoError::Cdp("DOM snapshot returned no element list".into()))?;
    let infos = conn
        .call(
            "Runtime.callFunctionOn",
            json!({ "objectId": array_id, "functionDeclaration": scripts::DOM_DESCRIBE, "returnByValue": true }),
        )
        .await?;
    let props = conn
        .call(
            "Runtime.getProperties",
            json!({ "objectId": array_id, "ownProperties": true }),
        )
        .await?;

    let mut out = Vec::new();
    for prop in props["result"].as_array().into_iter().flatten() {
        let (Some(index), Some(object_id)) = (
            prop["name"].as_str().and_then(|n| n.parse::<usize>().ok()),
            prop["value"]["objectId"].as_str(),
        ) else {
            continue;
        };
        let node = conn
            .call("DOM.describeNode", json!({ "objectId": object_id }))
            .await?;
        let Some(backend_node_id) = node["node"]["backendNodeId"].as_i64() else {
            continue;
        };
        let info = &infos["result"]["value"][index];
        out.push(RawNode {
            role: info["role"].as_str().unwrap_or("generic").to_string(),
            name: clean(info["name"].as_str().unwrap_or("")),
            value: info["value"].as_str().map(clean),
            focused: info["focused"].as_bool().unwrap_or(false),
            backend_node_id,
        });
    }
    let _ = conn
        .call(
            "Runtime.releaseObjectGroup",
            json!({ "objectGroup": GROUP }),
        )
        .await;
    Ok(out)
}

async fn capture_nodes(conn: &CdpConnection) -> FebecoResult<Vec<RawNode>> {
    match conn.call("Accessibility.getFullAXTree", json!({})).await {
        Ok(tree) => {
            let nodes = compress_ax_tree(tree["nodes"].as_array().map_or(&[], Vec::as_slice));
            if !nodes.is_empty() {
                return Ok(nodes);
            }
        }
        Err(e) => tracing::warn!("AX tree unavailable, using DOM fallback: {e}"),
    }
    dom_snapshot(conn).await
}

/// Calls `function` with the referenced element as `this`.
async fn call_on_node(
    conn: &CdpConnection,
    ref_id: &str,
    backend_node_id: i64,
    function: &str,
    args: Value,
) -> FebecoResult<Value> {
    let stale = || FebecoError::RefNotFound(format!("{ref_id} is no longer in the page"));
    let node = conn
        .call(
            "DOM.resolveNode",
            json!({ "backendNodeId": backend_node_id }),
        )
        .await
        .map_err(|_| stale())?;
    let object_id = node["object"]["objectId"].as_str().ok_or_else(stale)?;
    let mut reply = conn
        .call(
            "Runtime.callFunctionOn",
            json!({
                "objectId": object_id,
                "functionDeclaration": function,
                "arguments": args,
                "returnByValue": true,
                "userGesture": true,
            }),
        )
        .await?;
    // Fails harmlessly if the call navigated away.
    let _ = conn
        .call("Runtime.releaseObject", json!({ "objectId": object_id }))
        .await;
    if let Some(message) = exception_message(&reply) {
        return Err(FebecoError::Cdp(message));
    }
    Ok(reply["result"]["value"].take())
}

/// Centre of the element's first visible box, in viewport coordinates.
async fn click_point(conn: &CdpConnection, backend_node_id: i64) -> Option<(f64, f64)> {
    let params = json!({ "backendNodeId": backend_node_id });
    let _ = conn
        .call("DOM.scrollIntoViewIfNeeded", params.clone())
        .await;
    let reply = conn.call("DOM.getContentQuads", params).await.ok()?;
    let quad: Vec<f64> = reply["quads"][0]
        .as_array()?
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    if quad.len() != 8 {
        return None;
    }
    let x = (quad[0] + quad[2] + quad[4] + quad[6]) / 4.0;
    let y = (quad[1] + quad[3] + quad[5] + quad[7]) / 4.0;
    Some((x, y))
}

async fn press(conn: &CdpConnection, chord: &str) -> FebecoResult<()> {
    let (down, up) = input::key_events(chord)?;
    conn.call("Input.dispatchKeyEvent", down).await?;
    conn.call("Input.dispatchKeyEvent", up).await?;
    Ok(())
}

fn resolve(refs: &RefTable, ref_id: &str) -> FebecoResult<i64> {
    refs.resolve(ref_id)
        .ok_or_else(|| FebecoError::RefNotFound(ref_id.to_string()))
}

/// Executes one action; boxed because batches recurse.
fn perform<'a>(
    conn: &'a CdpConnection,
    refs: &'a RefTable,
    action: &'a ActionRequest,
    depth: usize,
) -> Pin<Box<dyn Future<Output = FebecoResult<()>> + Send + 'a>> {
    Box::pin(async move {
        match action {
            ActionRequest::Click { ref_id } => {
                let node = resolve(refs, ref_id)?;
                match click_point(conn, node).await {
                    Some((x, y)) => {
                        for (kind, button, buttons) in [
                            ("mouseMoved", "none", 0),
                            ("mousePressed", "left", 1),
                            ("mouseReleased", "left", 0),
                        ] {
                            conn.call(
                                "Input.dispatchMouseEvent",
                                json!({
                                    "type": kind, "x": x, "y": y,
                                    "button": button, "buttons": buttons, "clickCount": 1,
                                }),
                            )
                            .await?;
                        }
                    }
                    // No layout box (e.g. <option>): fall back to a DOM click.
                    None => {
                        let js = "function () { (this.nodeType === 1 ? this : this.parentElement).click(); }";
                        call_on_node(conn, ref_id, node, js, json!([])).await?;
                    }
                }
            }
            ActionRequest::Type {
                ref_id,
                text,
                clear_first,
            } => {
                let node = resolve(refs, ref_id)?;
                let args = json!([{ "value": clear_first }]);
                let focused =
                    call_on_node(conn, ref_id, node, scripts::PREPARE_TYPING, args).await?;
                if focused != true {
                    return Err(FebecoError::Cdp(format!(
                        "{ref_id} cannot take keyboard focus"
                    )));
                }
                if *clear_first {
                    press(conn, "Backspace").await?;
                }
                conn.call("Input.insertText", json!({ "text": text }))
                    .await?;
            }
            ActionRequest::Press { key } => press(conn, key).await?,
            ActionRequest::Scroll { delta_y } => {
                evaluate(conn, &format!("{}({delta_y})", scripts::SCROLL.trim())).await?;
            }
            ActionRequest::Select { ref_id, value } => {
                let node = resolve(refs, ref_id)?;
                let args = json!([{ "value": value }]);
                let problem =
                    call_on_node(conn, ref_id, node, scripts::SELECT_OPTION, args).await?;
                if let Some(message) = problem.as_str().filter(|m| !m.is_empty()) {
                    return Err(FebecoError::Cdp(message.to_string()));
                }
            }
            ActionRequest::Batch { actions } => {
                if depth >= MAX_BATCH_DEPTH {
                    return Err(FebecoError::Internal("batch nested too deeply".into()));
                }
                let loader = frame_info(conn).await?.1;
                for (i, step) in actions.iter().enumerate() {
                    let failed = |e: FebecoError| {
                        FebecoError::Internal(format!("batch step {}: {e}", i + 1))
                    };
                    // Let handlers run (and navigations start) between steps.
                    if i > 0 {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        wait_ready(conn).await;
                        // Backend node ids may be reused by the next document.
                        let uses_ref = !matches!(
                            step,
                            ActionRequest::Press { .. } | ActionRequest::Scroll { .. }
                        );
                        if uses_ref && frame_info(conn).await?.1 != loader {
                            return Err(failed(FebecoError::RefNotFound(
                                "page navigated during the batch".into(),
                            )));
                        }
                    }
                    perform(conn, refs, step, depth + 1).await.map_err(failed)?;
                }
            }
        }
        Ok(())
    })
}

/// Keeps the per-tab expert script registered for new documents and run in the
/// current one; `None` removes it.
async fn sync_expert_script(conn: &CdpConnection, source: Option<&str>) -> FebecoResult<()> {
    let mut registered = conn.expert_script.lock().await;
    if registered.as_ref().map(|(_, s)| s.as_str()) == source {
        return Ok(());
    }
    if let Some((identifier, _)) = registered.take() {
        conn.call(
            "Page.removeScriptToEvaluateOnNewDocument",
            json!({ "identifier": identifier }),
        )
        .await?;
    }
    if let Some(source) = source {
        let reply = conn
            .call(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": source }),
            )
            .await?;
        let identifier = reply["identifier"]
            .as_str()
            .ok_or_else(|| protocol("Page.addScriptToEvaluateOnNewDocument", "no identifier"))?;
        *registered = Some((identifier.to_string(), source.to_string()));
        // Registration only covers future documents.
        evaluate(conn, source).await?;
    }
    Ok(())
}

impl CdpEngine {
    /// Attaches to the DevTools endpoint of a Chrome listening on `port`.
    pub async fn connect(port: u16) -> FebecoResult<Self> {
        let engine = Self::new(port);
        engine.targets().await?;
        Ok(engine)
    }

    fn new(port: u16) -> Self {
        Self {
            port,
            tabs: Mutex::new(HashMap::new()),
            blocking: AtomicBool::new(true),
            turbo: AtomicBool::new(false),
            media_boost: AtomicBool::new(false),
            pure_locked: AtomicBool::new(false),
            blocked: Arc::new(AtomicU64::new(0)),
        }
    }

    async fn get_json(&self, path: &str) -> FebecoResult<Value> {
        let response = http::request(self.port, "GET", path).await?;
        if response.status != 200 {
            return Err(protocol(path, response.status));
        }
        serde_json::from_slice(&response.body).map_err(|e| protocol(path, e))
    }

    async fn targets(&self) -> FebecoResult<Vec<Target>> {
        let list = self.get_json("/json/list").await?;
        serde_json::from_value(list).map_err(|e| protocol("/json/list", e))
    }

    async fn target(&self, tab_id: &str) -> FebecoResult<Target> {
        self.targets()
            .await?
            .into_iter()
            .find(|t| t.id == tab_id && t.is_page())
            .ok_or_else(|| FebecoError::TabNotFound(tab_id.to_string()))
    }

    async fn tab(&self, tab_id: &str) -> FebecoResult<Arc<Tab>> {
        if let Some(tab) = self.tabs.lock().await.get(tab_id) {
            return Ok(tab.clone());
        }
        self.target(tab_id).await?;
        let mut tabs = self.tabs.lock().await;
        Ok(tabs
            .entry(tab_id.to_string())
            .or_insert_with(|| Tab::new(tab_id, false))
            .clone())
    }

    /// Returns the tab's live connection, attaching if necessary.
    async fn connection(&self, tab: &Tab) -> FebecoResult<Arc<CdpConnection>> {
        let mut slot = tab.conn.lock().await;
        if let Some(conn) = slot.as_ref().filter(|c| !c.is_closed()) {
            if tab.frozen.load(Ordering::SeqCst) {
                set_lifecycle(conn, "active").await?;
                if tab.agent {
                    set_focus_emulation(conn, true).await?;
                }
                tab.frozen.store(false, Ordering::SeqCst);
            }
            return Ok(conn.clone());
        }
        let ws_url = self
            .target(&tab.id)
            .await?
            .ws_url
            .ok_or_else(|| FebecoError::Cdp(format!("tab {} has no debugger url", tab.id)))?;
        let conn = Arc::new(CdpConnection::open(&ws_url, self.blocked.clone(), tab.agent).await?);
        if tab.frozen.load(Ordering::SeqCst) {
            set_lifecycle(&conn, "active").await?;
        }
        // Independent of each other, so send them all before awaiting any reply.
        tokio::try_join!(
            conn.call("Page.enable", json!({})),
            conn.call("DOM.enable", json!({})),
            async {
                if tab.agent || tab.expert().is_some() {
                    conn.call("Network.enable", json!({})).await?;
                }
                Ok(())
            },
            async {
                // Background tabs otherwise lose focus and stall input.
                if tab.agent {
                    set_focus_emulation(&conn, true).await?;
                }
                Ok(())
            },
        )?;
        // Backend node ids can only be resolved once the document was requested.
        conn.call("DOM.getDocument", json!({ "depth": 0 })).await?;
        if tab.agent || tab.expert().is_some() {
            self.apply_settings(&conn, tab).await?;
        }
        tab.frozen.store(false, Ordering::SeqCst);
        *slot = Some(conn.clone());
        Ok(conn)
    }

    /// The guard keeps the tab from being frozen while it is in use.
    async fn attach(
        &self,
        tab_id: &str,
    ) -> FebecoResult<(Arc<Tab>, Arc<CdpConnection>, OwnedRwLockReadGuard<()>)> {
        let tab = self.tab(tab_id).await?;
        let busy = tab.busy.clone().read_owned().await;
        let conn = self.connection(&tab).await?;
        Ok((tab, conn, busy))
    }

    /// Freezes an agent tab unless it is in front or playing media. The caller
    /// holds the tab's write lock.
    async fn freeze(&self, tab: &Tab) -> FebecoResult<bool> {
        let conn = self.connection(tab).await?;
        // Focus emulation makes a background tab count as visible.
        set_focus_emulation(&conn, false).await?;
        let frozen = async {
            if evaluate(&conn, scripts::IN_USE).await? != false {
                return Ok(false);
            }
            set_lifecycle(&conn, "frozen").await?;
            Ok(true)
        }
        .await;
        match frozen {
            Ok(true) => tab.frozen.store(true, Ordering::SeqCst),
            _ => set_focus_emulation(&conn, true).await?,
        }
        frozen
    }

    fn mode(&self) -> LoadMode {
        if self.turbo.load(Ordering::SeqCst) {
            LoadMode::Turbo
        } else {
            LoadMode::Standard
        }
    }

    /// Whether navigations return at DOMContentLoaded instead of the full load.
    fn returns_early(&self) -> bool {
        self.mode() == LoadMode::Turbo || self.media_boost.load(Ordering::SeqCst)
    }

    /// Pushes the current block list and media boost script to every attached
    /// agent tab.
    async fn reapply_settings(&self) -> FebecoResult<()> {
        let agents: Vec<Arc<Tab>> = self
            .tabs
            .lock()
            .await
            .values()
            .filter(|t| t.agent || t.expert().is_some())
            .cloned()
            .collect();
        for tab in agents {
            // Waits out an attach in progress, which may have read the old setting.
            let conn = tab.conn.lock().await.clone();
            // Detached tabs pick the setting up when they reconnect.
            if let Some(conn) = conn.filter(|c| !c.is_closed()) {
                if let Err(e) = self.apply_settings(&conn, &tab).await {
                    if !conn.is_closed() {
                        return Err(e);
                    }
                }
            }
        }
        Ok(())
    }

    /// The session plan for `tab`: its pinned expert, else the engine-wide settings.
    fn plan(&self, tab: &Tab) -> TabPlan {
        let trackers = self.blocking.load(Ordering::SeqCst);
        match tab.expert() {
            Some(expert) => expert_plan(expert, trackers),
            None => {
                let boost = self.media_boost.load(Ordering::SeqCst);
                TabPlan {
                    urls: blocklist::agent_blocked_urls(trackers, self.mode(), boost),
                    boost_script: boost,
                    expert_script: None,
                }
            }
        }
    }

    /// Brings a tab's session in line with its current settings.
    async fn apply_settings(&self, conn: &CdpConnection, tab: &Tab) -> FebecoResult<()> {
        let plan = self.plan(tab);
        conn.call("Network.setBlockedURLs", json!({ "urls": plan.urls }))
            .await?;
        self.sync_boost_script(conn, plan.boost_script).await?;
        sync_expert_script(conn, plan.expert_script.as_deref()).await
    }

    /// Registers the media boost script while `wanted` and removes it once it is
    /// not; never wanted means nothing is sent.
    async fn sync_boost_script(&self, conn: &CdpConnection, wanted: bool) -> FebecoResult<()> {
        // Held across the calls so concurrent toggles cannot register twice; the
        // caller's plan is computed from the flags just before.
        let mut registered = conn.boost_script.lock().await;
        if !wanted {
            if let Some(identifier) = registered.as_deref() {
                let params = json!({ "identifier": identifier });
                conn.call("Page.removeScriptToEvaluateOnNewDocument", params)
                    .await?;
                *registered = None;
            }
        } else if registered.is_none() {
            let params = json!({ "source": scripts::YOUTUBE_MEDIA_BOOST_INIT });
            let reply = conn
                .call("Page.addScriptToEvaluateOnNewDocument", params)
                .await?;
            let identifier = reply["identifier"].as_str().ok_or_else(|| {
                protocol("Page.addScriptToEvaluateOnNewDocument", "no identifier")
            })?;
            *registered = Some(identifier.to_string());
        }
        Ok(())
    }

    /// Creates a tab without bringing it to the front, via the browser endpoint.
    async fn create_background_target(&self) -> FebecoResult<String> {
        let version = self.get_json("/json/version").await?;
        let ws_url = version["webSocketDebuggerUrl"]
            .as_str()
            .ok_or_else(|| protocol("/json/version", "no browser websocket"))?;
        let browser = CdpConnection::open(ws_url, self.blocked.clone(), false).await?;
        let created = browser
            .call(
                "Target.createTarget",
                json!({ "url": "about:blank", "background": true }),
            )
            .await?;
        created["targetId"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| protocol("Target.createTarget", "no targetId"))
    }

    async fn create_foreground_target(&self) -> FebecoResult<String> {
        const PATH: &str = "/json/new?about:blank";
        let mut response = http::request(self.port, "PUT", PATH).await?;
        // Chrome before 111 only accepts GET.
        if response.status == 405 {
            response = http::request(self.port, "GET", PATH).await?;
        }
        if response.status != 200 {
            return Err(protocol("/json/new", response.status));
        }
        let target: Target =
            serde_json::from_slice(&response.body).map_err(|e| protocol("/json/new", e))?;
        Ok(target.id)
    }

    async fn navigate_tab(&self, tab: &Tab, url: &str) -> FebecoResult<()> {
        let conn = self.connection(tab).await?;
        let mut cache = tab.cache.lock().await;
        let mut events = conn.subscribe();
        let reply = conn.call("Page.navigate", json!({ "url": url })).await?;
        cache.refs.invalidate();
        cache.nodes = None;
        if let Some(error) = reply["errorText"].as_str().filter(|e| !e.is_empty()) {
            return Err(FebecoError::Cdp(format!("navigate {url}: {error}")));
        }
        // Without a loaderId this was a same-document navigation.
        if reply.get("loaderId").is_none() {
            return Ok(());
        }
        if self.returns_early() {
            let _ = tokio::time::timeout(LOAD_TIMEOUT, wait_parsed(&conn, &mut events)).await;
        } else {
            let loaded = async {
                loop {
                    match events.recv().await {
                        Ok(method) if method == "Page.loadEventFired" => break,
                        Ok(_) => {}
                        Err(RecvError::Lagged(_)) | Err(RecvError::Closed) => break,
                    }
                }
            };
            let _ = tokio::time::timeout(LOAD_TIMEOUT, loaded).await;
            wait_ready(&conn).await;
        }
        // Re-apply active collab state after navigation (and auto-show AI glow on agent tabs).
        let desired = tab.collab().or_else(|| {
            tab.agent.then(|| CollabState {
                mode: febeco_contracts::CollabMode::Working,
                label: "AI 제어 중".to_string(),
                reason: None,
                session: None,
            })
        });
        if let Some(state) = desired {
            if state.mode != febeco_contracts::CollabMode::Idle {
                if let Ok(js) = collab_state_js(&state) {
                    let _ = evaluate(&conn, &js).await;
                }
            }
        }
        Ok(())
    }

    /// Captures the page into the cache. Returns whether the document changed.
    async fn refresh(
        &self,
        conn: &CdpConnection,
        cache: &mut PageCache,
        renumber: bool,
    ) -> FebecoResult<bool> {
        let (url, loader_id) = frame_info(conn).await?;
        let raw = capture_nodes(conn).await?;
        let new_document = cache.loader_id != loader_id;
        if renumber {
            cache.refs.reset();
        } else if new_document {
            cache.refs.invalidate();
        }
        cache.nodes = Some(cache.refs.assign(raw));
        cache.url = url;
        cache.loader_id = loader_id;
        Ok(new_document)
    }
}

#[async_trait]
impl BrowserBackend for CdpEngine {
    async fn list_tabs(&self) -> FebecoResult<Vec<TabInfo>> {
        let pages: Vec<Target> = self
            .targets()
            .await?
            .into_iter()
            .filter(Target::is_page)
            .collect();
        let tabs = self.tabs.lock().await;
        let is_agent = |id: &str| tabs.get(id).is_some_and(|t| t.agent);
        // CDP exposes no "active tab" flag. /json/list is ordered by recent
        // activity, so take the first tab that is not one of ours.
        let active = pages
            .iter()
            .find(|p| !is_agent(&p.id))
            .map(|p| p.id.clone());
        Ok(pages
            .into_iter()
            .map(|p| {
                let agent = is_agent(&p.id);
                let is_active = active.as_deref() == Some(p.id.as_str());
                p.into_info(agent, is_active)
            })
            .collect())
    }

    async fn new_tab(&self, url: Option<&str>, agent_tab: bool) -> FebecoResult<TabInfo> {
        let id = if agent_tab {
            match self.create_background_target().await {
                Ok(id) => id,
                Err(e) => {
                    tracing::warn!("background tab unavailable, using /json/new: {e}");
                    self.create_foreground_target().await?
                }
            }
        } else {
            self.create_foreground_target().await?
        };
        let tab = Tab::new(&id, agent_tab);
        self.tabs.lock().await.insert(id.clone(), tab.clone());

        // Attach before navigating so blocking covers the first load.
        let busy = tab.busy.read().await;
        let setup = async {
            self.connection(&tab).await?;
            match url {
                Some(url) => self.navigate_tab(&tab, url).await,
                None => Ok(()),
            }
        };
        let outcome = setup.await;
        drop(busy);
        if let Err(e) = outcome {
            let _ = self.close_tab(&id).await;
            return Err(e);
        }
        Ok(self.target(&id).await?.into_info(agent_tab, !agent_tab))
    }

    async fn close_tab(&self, tab_id: &str) -> FebecoResult<()> {
        self.target(tab_id).await?;
        let response = http::request(self.port, "GET", &format!("/json/close/{tab_id}")).await?;
        if response.status != 200 {
            return Err(FebecoError::TabNotFound(tab_id.to_string()));
        }
        self.tabs.lock().await.remove(tab_id);
        Ok(())
    }

    async fn navigate(&self, tab_id: &str, url: &str) -> FebecoResult<TabInfo> {
        let tab = self.tab(tab_id).await?;
        let _busy = tab.busy.read().await;
        self.navigate_tab(&tab, url).await?;
        if self.returns_early() {
            // Skips the /json/list round trip. The title is not known without it,
            // and `url` is the requested one, before any redirect.
            return Ok(TabInfo {
                id: tab.id.clone(),
                title: String::new(),
                url: url.to_string(),
                is_agent_tab: tab.agent,
                active: false,
            });
        }
        Ok(self.target(tab_id).await?.into_info(tab.agent, false))
    }

    /// Ref ids start again at `e1` on every explicit snapshot.
    async fn snapshot(&self, tab_id: &str) -> FebecoResult<SnapshotResult> {
        let started = Instant::now();
        let (tab, conn, _busy) = self.attach(tab_id).await?;
        let mut cache = tab.cache.lock().await;
        self.refresh(&conn, &mut cache, true).await?;
        let title = evaluate(&conn, "document.title").await?;
        Ok(SnapshotResult {
            tab_id: tab_id.to_string(),
            url: cache.url.clone(),
            title: title.as_str().unwrap_or("").to_string(),
            nodes: cache.nodes.clone().unwrap_or_default(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }

    /// Delta against the cached snapshot, matched by `backendDOMNodeId`. Refs of
    /// surviving elements are kept, so earlier refs stay valid.
    async fn snapshot_delta(&self, tab_id: &str) -> FebecoResult<Option<String>> {
        let (tab, conn, _busy) = self.attach(tab_id).await?;
        let mut cache = tab.cache.lock().await;
        let Some(before) = cache.nodes.clone() else {
            return Ok(None);
        };
        let before_url = cache.url.clone();
        let new_document = self.refresh(&conn, &mut cache, false).await?;
        let delta = diff::structured_diff(
            &before,
            cache.nodes.as_deref().unwrap_or_default(),
            &before_url,
            &cache.url,
            new_document,
        );
        Ok(Some(format!(
            "mode: delta\ntab: {tab_id}\nurl: {:?}\nadded: {} removed: {} changed: {}\n{}",
            delta.new_url,
            delta.added.len(),
            delta.removed_refs.len(),
            delta.changed.len(),
            diff::render_compact_delta(&delta),
        )))
    }

    /// Refs of surviving elements stay valid afterwards. A failing single action
    /// is returned as `Err`; a failing batch may have had partial effects, so it
    /// returns `ok: false` together with the diff.
    async fn act(&self, tab_id: &str, action: ActionRequest) -> FebecoResult<ActionResult> {
        let started = Instant::now();
        let (tab, conn, _busy) = self.attach(tab_id).await?;
        ensure_ai_control(&conn).await?;
        let mut cache = tab.cache.lock().await;
        if cache.nodes.is_none() {
            self.refresh(&conn, &mut cache, false).await?;
        }
        // Refs from an earlier document must not hit nodes in the current one.
        if frame_info(&conn).await?.1 != cache.loader_id {
            cache.refs.invalidate();
        }
        let before = cache.nodes.clone().unwrap_or_default();
        let before_url = cache.url.clone();

        let error = match perform(&conn, &cache.refs, &action, 0).await {
            Ok(()) => None,
            Err(e) if matches!(action, ActionRequest::Batch { .. }) => Some(e.to_string()),
            Err(e) => return Err(e),
        };

        tokio::time::sleep(SETTLE).await;
        wait_ready(&conn).await;
        let diff = match self.refresh(&conn, &mut cache, false).await {
            Ok(new_document) => diff::diff(
                &before,
                cache.nodes.as_deref().unwrap_or_default(),
                &before_url,
                &cache.url,
                new_document,
            ),
            // The action already happened; do not report it as failed.
            Err(e) => {
                cache.nodes = None;
                cache.refs.invalidate();
                DiffSummary {
                    new_url: before_url,
                    summary: format!("page state unavailable after action: {e}"),
                    ..DiffSummary::default()
                }
            }
        };
        Ok(ActionResult {
            ok: error.is_none(),
            diff,
            elapsed_ms: started.elapsed().as_millis() as u64,
            error,
        })
    }

    async fn read_markdown(&self, tab_id: &str) -> FebecoResult<String> {
        let (_tab, conn, _busy) = self.attach(tab_id).await?;
        let value = evaluate(&conn, scripts::MARKDOWN).await?;
        Ok(value.as_str().unwrap_or("").to_string())
    }

    /// Case-insensitive substring match against the lines of the visible text.
    async fn grep_page(&self, tab_id: &str, query: &str) -> FebecoResult<Vec<String>> {
        let (_tab, conn, _busy) = self.attach(tab_id).await?;
        let text = evaluate(&conn, "document.body ? document.body.innerText : ''").await?;
        let needle = query.to_lowercase();
        Ok(text
            .as_str()
            .unwrap_or("")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && l.to_lowercase().contains(&needle))
            .take(MAX_GREP_LINES)
            .map(str::to_string)
            .collect())
    }

    async fn run_script(&self, tab_id: &str, js: &str) -> FebecoResult<RunScriptResult> {
        let started = Instant::now();
        let (_tab, conn, _busy) = self.attach(tab_id).await?;
        let params = json!({
            "expression": js,
            "awaitPromise": true,
            "returnByValue": true,
            "userGesture": true,
            // Lets Chrome kill synchronous loops, which would wedge the tab.
            "timeout": SCRIPT_TIMEOUT.as_millis() as u64,
        });
        let reply = conn
            .call_with_timeout(
                "Runtime.evaluate",
                params,
                SCRIPT_TIMEOUT + Duration::from_secs(1),
            )
            .await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let mut reply = match reply {
            Ok(reply) => reply,
            // Chrome reports a terminated script as a generic internal error.
            Err(e) if started.elapsed() >= SCRIPT_TIMEOUT => {
                tracing::debug!("script timed out: {e}");
                return Err(FebecoError::Timeout("script exceeded 30s".into()));
            }
            Err(e) => return Err(e),
        };
        let error = exception_message(&reply);
        let value = match reply["result"].get("unserializableValue") {
            Some(v) => v.clone(),
            None => reply["result"]["value"].take(),
        };
        Ok(RunScriptResult {
            ok: error.is_none(),
            value: if error.is_none() { value } else { Value::Null },
            elapsed_ms,
            error,
        })
    }

    async fn screenshot_png(&self, tab_id: &str) -> FebecoResult<Vec<u8>> {
        let (tab, conn, _busy) = self.attach(tab_id).await?;
        let _frame = tab.frame.lock().await;
        capture(&conn, json!({ "format": "png" })).await
    }

    /// Captures the visible viewport. With `skip_if_unchanged`, a frame
    /// identical to the previous one from this method comes back with
    /// `unchanged` set and no bytes.
    async fn screenshot_with_options(
        &self,
        tab_id: &str,
        opts: ScreenshotOptions,
    ) -> FebecoResult<ScreenshotResult> {
        let started = Instant::now();
        if opts.max_width == Some(0) {
            return Err(protocol("screenshot", "max_width must be at least 1"));
        }
        let (tab, conn, _busy) = self.attach(tab_id).await?;
        let mut last = tab.frame.lock().await;
        let mut params = screenshot::params(&opts);
        if let Some(max_width) = opts.max_width {
            let metrics = conn.call("Page.getLayoutMetrics", json!({})).await?;
            let ratio = evaluate(&conn, "window.devicePixelRatio").await?;
            let viewport = &metrics["cssVisualViewport"];
            let ratio = ratio.as_f64().unwrap_or(1.0);
            if let Some(clip) = screenshot::downscale_clip(viewport, ratio, max_width) {
                params["clip"] = clip;
            }
        }
        let mut bytes = capture(&conn, params).await?;
        let (width, height) = screenshot::dimensions(&bytes).unwrap_or_default();
        let hash = screenshot::frame_hash(&bytes);
        let unchanged = last.replace(hash) == Some(hash) && opts.skip_if_unchanged;
        if unchanged {
            bytes = Vec::new();
        }
        Ok(ScreenshotResult {
            bytes,
            mime_type: opts.format.mime_type().to_string(),
            width,
            height,
            unchanged,
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
            backend: "cdp".to_string(),
        })
    }

    async fn print_pdf(&self, tab_id: &str, opts: PdfOptions) -> FebecoResult<Vec<u8>> {
        let (_tab, conn, _busy) = self.attach(tab_id).await?;
        let params = json!({
            "landscape": opts.landscape,
            "printBackground": opts.print_background,
        });
        let reply = conn.call("Page.printToPDF", params).await?;
        decode_data("Page.printToPDF", &reply)
    }

    /// Sets `window.__FEBECO_COLLAB_STATUS__` in the current document and
    /// remembers it on the tab so the AI glow persists across navigations.
    async fn set_collab_state(
        &self,
        tab_id: &str,
        state: CollabState,
    ) -> FebecoResult<CollabState> {
        let js = collab_state_js(&state)?;
        let (tab, _conn, _busy) = self.attach(tab_id).await?;
        let result = self.run_script(tab_id, &js).await?;
        match result.error {
            Some(error) => Err(FebecoError::Cdp(error)),
            None => {
                tab.set_collab(Some(state.clone()));
                Ok(state)
            }
        }
    }

    /// Freezes background agent tabs (CDP cannot discard them); the next
    /// operation on a frozen tab thaws it. Every other page is reported as
    /// skipped: kept, user-owned, busy, in front, playing media, already frozen
    /// or failed.
    async fn discard_inactive_tabs(&self, keep_tab_ids: &[String]) -> FebecoResult<DiscardReport> {
        let pages = self.targets().await?.into_iter().filter(Target::is_page);
        let mut report = DiscardReport::default();
        for page in pages {
            let tab = self.tabs.lock().await.get(&page.id).cloned();
            let mut discarded = false;
            if let Some(tab) = tab.filter(|t| t.agent && !keep_tab_ids.contains(&t.id)) {
                if let Ok(_idle) = tab.busy.try_write() {
                    if !tab.frozen.load(Ordering::SeqCst) {
                        discarded = self.freeze(&tab).await.unwrap_or_else(|e| {
                            tracing::warn!("cannot freeze tab {}: {e}", tab.id);
                            false
                        });
                    }
                }
            }
            if discarded {
                report.discarded_tabs.push(page.id);
            } else {
                report.skipped_tabs.push(page.id);
            }
        }
        Ok(report)
    }

    async fn set_tracker_blocking(&self, enabled: bool) -> FebecoResult<BlockStats> {
        self.blocking.store(enabled, Ordering::SeqCst);
        self.reapply_settings().await?;
        self.block_stats().await
    }

    /// Turbo blocks images, fonts and media in agent tabs, and makes every
    /// navigation return once the document is parsed. Loaded pages are not
    /// reloaded.
    async fn set_load_mode(&self, mode: LoadMode) -> FebecoResult<LoadMode> {
        self.turbo.store(mode == LoadMode::Turbo, Ordering::SeqCst);
        self.reapply_settings().await?;
        Ok(mode)
    }

    async fn load_mode(&self) -> FebecoResult<LoadMode> {
        Ok(self.mode())
    }

    /// Off by default. Blocks Naver and YouTube ad / logging endpoints in agent
    /// tabs, leaving video streams alone, and makes every navigation return once
    /// the document is parsed (`navigate` then reports no title). Documents
    /// loaded afterwards on YouTube also get Ambient Mode and hover previews
    /// hidden; already loaded ones keep what they have. `enabled` in the reply is
    /// the media boost state, not the tracker blocking one.
    async fn set_media_boost(&self, enabled: bool) -> FebecoResult<BlockStats> {
        self.media_boost.store(enabled, Ordering::SeqCst);
        self.reapply_settings().await?;
        Ok(BlockStats {
            blocked_requests: self.blocked.load(Ordering::Relaxed),
            enabled,
        })
    }

    async fn media_boost(&self) -> FebecoResult<bool> {
        Ok(self.media_boost.load(Ordering::SeqCst))
    }

    /// Pins `expert` to one tab, replacing the engine-wide settings there.
    /// `Pure` removes blocking and registered scripts (only the badge variable
    /// is set once in the current document); `Media` adds media boost, `Social`
    /// social telemetry blocking plus the video memory guard, `AgentTurbo` Turbo
    /// asset blocking. Under `RouterMode::PureLocked` every request is applied as
    /// `Pure`; the returned expert is the one in effect.
    async fn apply_tab_expert(&self, tab_id: &str, expert: ExpertKind) -> FebecoResult<ExpertKind> {
        let expert = if self.pure_locked.load(Ordering::SeqCst) {
            ExpertKind::Pure
        } else {
            expert
        };
        let (tab, conn, _busy) = self.attach(tab_id).await?;
        tab.set_expert(Some(expert));
        // Blocking needs the Network domain, which user tabs have not enabled.
        conn.call("Network.enable", json!({})).await?;
        self.apply_settings(&conn, &tab).await?;
        if expert == ExpertKind::Pure {
            evaluate(&conn, &expert_label_js(expert)).await?;
        }
        Ok(expert)
    }

    /// `PureLocked` forces every tab to `Pure` now and for later requests.
    async fn set_router_mode(&self, mode: RouterMode) -> FebecoResult<RouterMode> {
        self.pure_locked
            .store(mode == RouterMode::PureLocked, Ordering::SeqCst);
        if mode == RouterMode::PureLocked {
            let pinned: Vec<Arc<Tab>> = self
                .tabs
                .lock()
                .await
                .values()
                .filter(|t| t.expert().is_some_and(|e| e != ExpertKind::Pure))
                .cloned()
                .collect();
            for tab in pinned {
                self.apply_tab_expert(&tab.id, ExpertKind::Pure).await?;
            }
        }
        Ok(mode)
    }

    async fn router_mode(&self) -> FebecoResult<RouterMode> {
        Ok(if self.pure_locked.load(Ordering::SeqCst) {
            RouterMode::PureLocked
        } else {
            RouterMode::AutoMoe
        })
    }

    async fn block_stats(&self) -> FebecoResult<BlockStats> {
        Ok(BlockStats {
            blocked_requests: self.blocked.load(Ordering::Relaxed),
            enabled: self.blocking.load(Ordering::SeqCst),
        })
    }
}

fn collab_state_js(state: &CollabState) -> FebecoResult<String> {
    let json = serde_json::to_string(state).map_err(|e| FebecoError::Internal(e.to_string()))?;
    let ctrl = match state.mode {
        febeco_contracts::CollabMode::NeedsHuman => Some("user"),
        febeco_contracts::CollabMode::Working => Some("ai"),
        febeco_contracts::CollabMode::Idle => None,
    };
    Ok(match ctrl {
        Some(c) => format!(
            "void ((window.__FEBECO_COLLAB_STATUS__ = {json}), (window.__FEBECO_CONTROL__ = '{c}'), (document.documentElement && document.documentElement.setAttribute('data-febeco-control', '{c}')))"
        ),
        None => format!(
            "void ((window.__FEBECO_COLLAB_STATUS__ = {json}), (window.__FEBECO_CONTROL__ = 'ai'), (document.documentElement && document.documentElement.removeAttribute('data-febeco-control')))"
        ),
    })
}

async fn ensure_ai_control(conn: &CdpConnection) -> FebecoResult<()> {
    let check_js = "(() => { \
        const ctrl = (document.documentElement && document.documentElement.getAttribute('data-febeco-control')) || window.__FEBECO_CONTROL__ || 'ai'; \
        if (ctrl === 'user') return 'user'; \
        if (!window.__FEBECO_COLLAB_STATUS__ || window.__FEBECO_COLLAB_STATUS__.mode === 'idle') { \
            window.__FEBECO_COLLAB_STATUS__ = { mode: 'working', label: 'AI 제어 중' }; \
        } \
        return 'ai'; \
    })()";
    if let Ok(val) = evaluate(conn, check_js).await {
        if val.as_str() == Some("user") {
            return Err(FebecoError::Protocol(
                "human_has_control: 사용자가 [권한 얻기]로 제어 중입니다. [AI에 권한 주기]를 누를 때까지 대기하세요.".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod expert_tests {
    use super::*;

    #[test]
    fn pure_plan_injects_nothing() {
        for trackers in [false, true] {
            let plan = expert_plan(ExpertKind::Pure, trackers);
            assert!(plan.urls.is_empty());
            assert!(!plan.boost_script);
            assert!(plan.expert_script.is_none());
        }
    }

    #[test]
    fn media_plan_enables_boost() {
        let plan = expert_plan(ExpertKind::Media, true);
        assert!(plan.boost_script);
        assert!(plan.urls.ends_with(&blocklist::media_boost_url_patterns()));
        let js = plan.expert_script.unwrap();
        assert!(js.contains("__FEBECO_EXPERT__ = 'Media'"));
        assert!(!js.contains("IntersectionObserver"));
    }

    #[test]
    fn social_plan_blocks_and_injects_guard() {
        let plan = expert_plan(ExpertKind::Social, true);
        assert!(!plan.boost_script);
        assert!(plan.urls.ends_with(&blocklist::social_boost_url_patterns()));
        let js = plan.expert_script.unwrap();
        assert!(js.contains("__FEBECO_EXPERT__ = 'Social'"));
        assert!(js.contains("IntersectionObserver") && js.contains("MutationObserver"));
    }

    #[test]
    fn turbo_plan_blocks_assets() {
        let plan = expert_plan(ExpertKind::AgentTurbo, false);
        assert_eq!(plan.urls, blocklist::turbo_blocked_url_patterns());
        assert!(plan
            .expert_script
            .unwrap()
            .contains("__FEBECO_EXPERT__ = 'Turbo'"));
    }

    #[tokio::test]
    async fn router_mode_roundtrip() {
        let engine = CdpEngine::new(1);
        assert_eq!(engine.router_mode().await.unwrap(), RouterMode::AutoMoe);
        assert_eq!(
            engine
                .set_router_mode(RouterMode::PureLocked)
                .await
                .unwrap(),
            RouterMode::PureLocked
        );
        assert_eq!(engine.router_mode().await.unwrap(), RouterMode::PureLocked);
        engine.set_router_mode(RouterMode::AutoMoe).await.unwrap();
        assert_eq!(engine.router_mode().await.unwrap(), RouterMode::AutoMoe);
    }
}
