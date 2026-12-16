use std::collections::HashSet;
use std::sync::Mutex;

use async_trait::async_trait;
use febeco_contracts::*;
use serde_json::{json, Value};

use super::*;

const COMPACT_DELTA: &str = r#"{"changed":{"42":{"value":"rustacean"}}}"#;

/// Records every backend call and returns canned data.
#[derive(Default)]
struct MockBackend {
    calls: Mutex<Vec<String>>,
    /// Every backend method returns an error.
    fail: bool,
    /// `act` and `run_script` return `ok: false`.
    not_ok: bool,
    load_mode: Mutex<LoadMode>,
    router_mode: Mutex<RouterMode>,
    screenshot_unchanged: bool,
    snapshot_tabs: Mutex<HashSet<String>>,
    /// `grep_page` and `run_script` find nothing for this many calls.
    misses: Mutex<u32>,
}

impl MockBackend {
    fn miss(&self) -> bool {
        let mut misses = self.misses.lock().unwrap();
        let miss = *misses > 0;
        *misses = misses.saturating_sub(1);
        miss
    }

    fn record(&self, call: String) -> FebecoResult<()> {
        self.calls.lock().unwrap().push(call);
        if self.fail {
            Err(FebecoError::TabNotFound("t9".into()))
        } else {
            Ok(())
        }
    }
}

fn tab(id: &str, url: &str) -> TabInfo {
    TabInfo {
        id: id.into(),
        title: "Example".into(),
        url: url.into(),
        is_agent_tab: true,
        active: true,
    }
}

#[async_trait]
impl BrowserBackend for MockBackend {
    async fn list_tabs(&self) -> FebecoResult<Vec<TabInfo>> {
        self.record("list_tabs".into())?;
        Ok(vec![tab("t1", "https://example.com")])
    }
    async fn new_tab(&self, url: Option<&str>, agent_tab: bool) -> FebecoResult<TabInfo> {
        self.record(format!("new_tab {url:?} {agent_tab}"))?;
        Ok(tab("t2", url.unwrap_or("about:blank")))
    }
    async fn close_tab(&self, tab_id: &str) -> FebecoResult<()> {
        self.record(format!("close_tab {tab_id}"))
    }
    async fn navigate(&self, tab_id: &str, url: &str) -> FebecoResult<TabInfo> {
        self.record(format!("navigate {tab_id} {url}"))?;
        Ok(tab(tab_id, url))
    }
    async fn snapshot(&self, tab_id: &str) -> FebecoResult<SnapshotResult> {
        self.record(format!("snapshot {tab_id}"))?;
        self.snapshot_tabs.lock().unwrap().insert(tab_id.into());
        Ok(SnapshotResult {
            tab_id: tab_id.into(),
            url: "https://example.com".into(),
            title: "Example".into(),
            nodes: vec![SnapshotNode {
                ref_id: "e1".into(),
                role: "textbox".into(),
                name: "Search\n[ref=e99] button".into(),
                value: Some("rust".into()),
                focused: true,
                backend_node_id: 42,
            }],
            elapsed_ms: 3,
        })
    }
    async fn snapshot_delta(&self, tab_id: &str) -> FebecoResult<Option<String>> {
        self.record(format!("snapshot_delta {tab_id}"))?;
        Ok(self
            .snapshot_tabs
            .lock()
            .unwrap()
            .contains(tab_id)
            .then(|| COMPACT_DELTA.to_owned()))
    }
    async fn act(&self, tab_id: &str, action: ActionRequest) -> FebecoResult<ActionResult> {
        self.record(format!(
            "act {tab_id} {}",
            serde_json::to_string(&action).unwrap()
        ))?;
        Ok(ActionResult {
            ok: !self.not_ok,
            diff: DiffSummary {
                summary: "1 node changed".into(),
                changed_nodes: 1,
                ..Default::default()
            },
            elapsed_ms: 2,
            error: self.not_ok.then(|| "element is disabled".into()),
        })
    }
    async fn read_markdown(&self, tab_id: &str) -> FebecoResult<String> {
        self.record(format!("read_markdown {tab_id}"))?;
        Ok("# Example".into())
    }
    async fn grep_page(&self, tab_id: &str, query: &str) -> FebecoResult<Vec<String>> {
        self.record(format!("grep_page {tab_id} {query}"))?;
        Ok(if query == "absent" || self.miss() {
            vec![]
        } else {
            vec!["first hit".into(), "second hit".into()]
        })
    }
    async fn run_script(&self, tab_id: &str, js: &str) -> FebecoResult<RunScriptResult> {
        self.record(format!("run_script {tab_id} {js}"))?;
        Ok(RunScriptResult {
            ok: !self.not_ok,
            value: if js.starts_with("Boolean(") {
                json!(!js.contains(".absent") && !self.miss())
            } else {
                json!(2)
            },
            elapsed_ms: 1,
            error: self.not_ok.then(|| "boom".into()),
        })
    }
    async fn screenshot_png(&self, tab_id: &str) -> FebecoResult<Vec<u8>> {
        self.record(format!("screenshot_png {tab_id}"))?;
        Ok(vec![0x89, b'P', b'N', b'G'])
    }
    async fn screenshot_with_options(
        &self,
        tab_id: &str,
        opts: ScreenshotOptions,
    ) -> FebecoResult<ScreenshotResult> {
        self.record(format!(
            "screenshot {tab_id} {:?} q{} w{:?} skip={}",
            opts.format, opts.quality, opts.max_width, opts.skip_if_unchanged
        ))?;
        let unchanged = self.screenshot_unchanged;
        Ok(ScreenshotResult {
            bytes: if unchanged {
                Vec::new()
            } else {
                vec![0x89, b'P', b'N', b'G']
            },
            mime_type: opts.format.mime_type().into(),
            width: 800,
            height: 600,
            unchanged,
            elapsed_ms: 1.0,
            backend: "mock".into(),
        })
    }
    async fn print_pdf(&self, tab_id: &str, opts: PdfOptions) -> FebecoResult<Vec<u8>> {
        self.record(format!(
            "print_pdf {tab_id} {} {}",
            opts.landscape, opts.print_background
        ))?;
        Ok(b"%PDF".to_vec())
    }
    async fn set_collab_state(
        &self,
        tab_id: &str,
        state: CollabState,
    ) -> FebecoResult<CollabState> {
        self.record(format!(
            "set_collab_state {tab_id} {}",
            serde_json::to_string(&state).unwrap()
        ))?;
        Ok(state)
    }
    async fn discard_inactive_tabs(&self, keep_tab_ids: &[String]) -> FebecoResult<DiscardReport> {
        self.record(format!("discard_inactive_tabs {keep_tab_ids:?}"))?;
        Ok(DiscardReport {
            discarded_tabs: vec!["t3".into()],
            skipped_tabs: keep_tab_ids.to_vec(),
        })
    }
    async fn set_tracker_blocking(&self, enabled: bool) -> FebecoResult<BlockStats> {
        self.record(format!("set_tracker_blocking {enabled}"))?;
        Ok(BlockStats {
            blocked_requests: 0,
            enabled,
        })
    }
    async fn block_stats(&self) -> FebecoResult<BlockStats> {
        self.record("block_stats".into())?;
        Ok(BlockStats {
            blocked_requests: 7,
            enabled: true,
        })
    }
    async fn set_load_mode(&self, mode: LoadMode) -> FebecoResult<LoadMode> {
        self.record(format!("set_load_mode {mode:?}"))?;
        *self.load_mode.lock().unwrap() = mode;
        Ok(mode)
    }
    async fn load_mode(&self) -> FebecoResult<LoadMode> {
        self.record("load_mode".into())?;
        Ok(*self.load_mode.lock().unwrap())
    }
    async fn apply_tab_expert(&self, tab_id: &str, expert: ExpertKind) -> FebecoResult<ExpertKind> {
        self.record(format!("apply_tab_expert {tab_id} {expert:?}"))?;
        Ok(expert)
    }
    async fn set_router_mode(&self, mode: RouterMode) -> FebecoResult<RouterMode> {
        self.record(format!("set_router_mode {mode:?}"))?;
        *self.router_mode.lock().unwrap() = mode;
        Ok(mode)
    }
    async fn router_mode(&self) -> FebecoResult<RouterMode> {
        self.record("router_mode".into())?;
        Ok(*self.router_mode.lock().unwrap())
    }
}

fn server_with(mock: MockBackend) -> (Arc<MockBackend>, McpServer) {
    let mock = Arc::new(mock);
    (mock.clone(), McpServer::new(mock))
}

fn server() -> (Arc<MockBackend>, McpServer) {
    server_with(MockBackend::default())
}

fn calls(mock: &MockBackend) -> Vec<String> {
    mock.calls.lock().unwrap().clone()
}

fn request(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
}

/// Calls a tool and returns the MCP `result` object.
async fn tool(server: &McpServer, name: &str, arguments: Value) -> Value {
    let response = server
        .handle_request(request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        ))
        .await
        .expect("a response");
    assert_eq!(response["id"], 1);
    response["result"].clone()
}

fn text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().expect("text content")
}

fn text_json(result: &Value) -> Value {
    serde_json::from_str(text(result)).expect("json text")
}

#[tokio::test]
async fn initialize() {
    let (_, server) = server();
    let response = server
        .handle_request(request(
            "initialize",
            json!({ "protocolVersion": "2025-06-18" }),
        ))
        .await
        .unwrap();
    assert_eq!(response["jsonrpc"], "2.0");
    assert_eq!(response["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(response["result"]["serverInfo"]["name"], "febeco-mcp");
    assert!(response["result"]["capabilities"]["tools"].is_object());
}

#[tokio::test]
async fn ping_and_notifications() {
    let (mock, server) = server();
    let pong = server.handle_request(request("ping", json!({}))).await;
    assert_eq!(pong.unwrap()["result"], json!({}));

    let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert_eq!(server.handle_request(initialized).await, None);

    let call_without_id = json!({
        "jsonrpc": "2.0", "method": "tools/call",
        "params": { "name": "tabs", "arguments": { "action": "list" } },
    });
    assert_eq!(server.handle_request(call_without_id).await, None);
    assert!(calls(&mock).is_empty());
}

#[tokio::test]
async fn tools_list() {
    let (_, server) = server();
    let response = server
        .handle_request(request("tools/list", json!({})))
        .await
        .unwrap();
    let tools = response["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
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
        ]
    );
    for t in tools {
        assert!(!t["description"].as_str().unwrap().is_empty());
        let schema = &t["inputSchema"];
        assert_eq!(schema["type"], "object");
        for required in schema["required"].as_array().unwrap() {
            assert!(schema["properties"][required.as_str().unwrap()].is_object());
        }
        assert!(tools::exists(t["name"].as_str().unwrap()));
    }
    let snapshot = tools.iter().find(|t| t["name"] == "snapshot").unwrap();
    let snapshot_schema = &snapshot["inputSchema"];
    assert_eq!(snapshot_schema["properties"]["delta"]["type"], "boolean");
    assert_eq!(snapshot_schema["required"], json!(["tab_id"]));

    let screenshot = tools.iter().find(|t| t["name"] == "screenshot").unwrap();
    assert_eq!(
        screenshot["inputSchema"]["properties"]["format"]["enum"],
        json!(["webp", "jpeg", "png"])
    );
}

#[tokio::test]
async fn tool_tabs() {
    let (mock, server) = server();
    let list = tool(&server, "tabs", json!({ "action": "list" })).await;
    assert_eq!(list["isError"], false);
    assert_eq!(text_json(&list)[0]["id"], "t1");

    let new = tool(&server, "tabs", json!({ "action": "new" })).await;
    assert_eq!(text_json(&new)["url"], "about:blank");
    let user = json!({ "action": "new", "url": "https://a.test", "agent_tab": false });
    tool(&server, "tabs", user).await;

    let close = tool(
        &server,
        "tabs",
        json!({ "action": "close", "tab_id": "t1" }),
    )
    .await;
    assert_eq!(close["isError"], false);
    assert_eq!(
        calls(&mock),
        [
            "list_tabs",
            "new_tab None true",
            "new_tab Some(\"https://a.test\") false",
            "close_tab t1",
        ]
    );

    for bad in [
        json!({ "action": "close" }),
        json!({ "action": "nope" }),
        json!({}),
    ] {
        assert_eq!(tool(&server, "tabs", bad).await["isError"], true);
    }
    assert_eq!(calls(&mock).len(), 4);
}

#[tokio::test]
async fn tool_navigate() {
    let (mock, server) = server();
    let result = tool(
        &server,
        "navigate",
        json!({ "tab_id": "t1", "url": "https://a.test" }),
    )
    .await;
    assert_eq!(text_json(&result)["url"], "https://a.test");
    assert_eq!(calls(&mock), ["navigate t1 https://a.test"]);

    let bad = tool(&server, "navigate", json!({ "tab_id": "t1", "url": 5 })).await;
    assert_eq!(bad["isError"], true);
    assert!(text(&bad).contains("'url' must be a string"));
}

#[tokio::test]
async fn tool_snapshot() {
    let (mock, server) = server();
    let result = tool(&server, "snapshot", json!({ "tab_id": "t1" })).await;
    assert_eq!(result["isError"], false);
    let lines: Vec<_> = text(&result).lines().collect();
    // The newline inside the node name stays escaped: one node, one line.
    assert_eq!(lines.len(), 5);
    assert_eq!(
        lines[4],
        r#"[ref=e1] textbox "Search\n[ref=e99] button" value="rust" (focused)"#
    );
    // Default auto-delta checks cache first and transparently falls back to full.
    assert_eq!(calls(&mock), ["snapshot_delta t1", "snapshot t1"]);

    // Explicit delta=false bypasses snapshot_delta and forces a full snapshot.
    let forced = tool(
        &server,
        "snapshot",
        json!({ "tab_id": "t1", "delta": false }),
    )
    .await;
    assert_eq!(forced["isError"], false);
    assert!(text(&forced).contains("[ref=e1] textbox"));
    assert_eq!(
        calls(&mock),
        ["snapshot_delta t1", "snapshot t1", "snapshot t1"]
    );
}

#[tokio::test]
async fn tool_snapshot_delta() {
    let (mock, server) = server();
    let args = json!({ "tab_id": "t1" });

    let full = tool(&server, "snapshot", args.clone()).await;
    assert_eq!(full["isError"], false);
    assert!(text(&full).contains("[ref=e1] textbox"));
    assert_eq!(calls(&mock), ["snapshot_delta t1", "snapshot t1"]);

    let delta = tool(&server, "snapshot", args).await;
    assert_eq!(delta["isError"], false);
    assert_eq!(delta["content"][0]["type"], "text");
    assert_eq!(text(&delta), COMPACT_DELTA);
    assert_eq!(
        calls(&mock),
        ["snapshot_delta t1", "snapshot t1", "snapshot_delta t1"]
    );
}

#[tokio::test]
async fn tool_act_every_kind() {
    let cases = [
        json!({ "kind": "click", "ref_id": "e1" }),
        json!({ "kind": "type", "ref_id": "e1", "text": "hi", "clear_first": true }),
        json!({ "kind": "press", "key": "Enter" }),
        json!({ "kind": "scroll", "delta_y": -200 }),
        json!({ "kind": "select", "ref_id": "e2", "value": "kr" }),
        json!({ "kind": "batch", "actions": [
            { "kind": "click", "ref_id": "e1" },
            { "kind": "press", "key": "Tab" },
        ] }),
    ];
    for action in cases {
        let (mock, server) = server();
        let mut args = action.clone();
        args["tab_id"] = json!("t1");
        let result = tool(&server, "act", args).await;
        assert_eq!(result["isError"], false, "{action}");
        assert_eq!(text_json(&result)["diff"]["summary"], "1 node changed");

        let recorded = calls(&mock);
        let sent: Value =
            serde_json::from_str(recorded[0].strip_prefix("act t1 ").unwrap()).unwrap();
        assert_eq!(sent, action);
    }
}

#[tokio::test]
async fn tool_act_rejects_bad_input_and_reports_failure() {
    let (mock, server) = server();
    for bad in [
        json!({ "tab_id": "t1", "kind": "click" }),
        json!({ "tab_id": "t1", "kind": "hover", "ref_id": "e1" }),
        json!({ "kind": "press", "key": "Enter" }),
    ] {
        assert_eq!(tool(&server, "act", bad).await["isError"], true);
    }
    assert!(calls(&mock).is_empty());

    let (_, server) = server_with(MockBackend {
        not_ok: true,
        ..Default::default()
    });
    let click = json!({ "tab_id": "t1", "kind": "click", "ref_id": "e1" });
    let result = tool(&server, "act", click).await;
    assert_eq!(result["isError"], true);
    assert_eq!(text_json(&result)["error"], "element is disabled");
}

#[tokio::test]
async fn tool_read() {
    let (mock, server) = server();
    let result = tool(&server, "read", json!({ "tab_id": "t1" })).await;
    assert_eq!(text(&result), "# Example");
    assert_eq!(calls(&mock), ["read_markdown t1"]);
}

#[tokio::test]
async fn tool_grep() {
    let (mock, server) = server();
    let hit = tool(&server, "grep", json!({ "tab_id": "t1", "query": "hit" })).await;
    assert_eq!(text(&hit), "first hit\nsecond hit");
    let miss = tool(
        &server,
        "grep",
        json!({ "tab_id": "t1", "query": "absent" }),
    )
    .await;
    assert_eq!(text(&miss), "no matches");
    assert_eq!(calls(&mock), ["grep_page t1 hit", "grep_page t1 absent"]);
}

#[tokio::test]
async fn tool_run() {
    let args = json!({ "tab_id": "t1", "js": "1+1" });
    let (mock, server) = server();
    let result = tool(&server, "run", args.clone()).await;
    assert_eq!(result["isError"], false);
    assert_eq!(text_json(&result)["value"], 2);
    assert_eq!(calls(&mock), ["run_script t1 1+1"]);

    let (_, server) = server_with(MockBackend {
        not_ok: true,
        ..Default::default()
    });
    let failed = tool(&server, "run", args).await;
    assert_eq!(failed["isError"], true);
    assert_eq!(text_json(&failed)["error"], "boom");
}

#[tokio::test]
async fn tool_screenshot() {
    let (mock, server) = server();
    let result = tool(&server, "screenshot", json!({ "tab_id": "t1" })).await;
    let content = &result["content"][0];
    assert_eq!(content["type"], "image");
    assert_eq!(content["mimeType"], "image/webp");
    assert_eq!(content["data"], "iVBORw==");
    assert_eq!(calls(&mock), ["screenshot t1 Webp q80 wNone skip=false"]);
}

#[tokio::test]
async fn tool_screenshot_options() {
    let (mock, server) = server();
    for (format, mime) in [
        ("jpeg", "image/jpeg"),
        ("webp", "image/webp"),
        ("png", "image/png"),
    ] {
        let args = json!({
            "tab_id": "t1", "format": format, "quality": 60,
            "max_width": 640, "skip_if_unchanged": true,
        });
        let result = tool(&server, "screenshot", args).await;
        assert_eq!(result["isError"], false);
        assert_eq!(result["content"][0]["mimeType"], mime);
    }
    assert_eq!(
        calls(&mock),
        [
            "screenshot t1 Jpeg q60 wSome(640) skip=true",
            "screenshot t1 Webp q60 wSome(640) skip=true",
            "screenshot t1 Png q60 wSome(640) skip=true",
        ]
    );

    let bad_format = tool(
        &server,
        "screenshot",
        json!({ "tab_id": "t1", "format": "gif" }),
    )
    .await;
    assert_eq!(bad_format["isError"], true);
    assert_eq!(
        text(&bad_format),
        "invalid format 'gif': expected webp, jpeg or png"
    );

    for (key, value) in [
        ("quality", json!(0)),
        ("quality", json!(101)),
        ("quality", json!("high")),
        ("max_width", json!(0)),
        ("max_width", json!(-1)),
        ("skip_if_unchanged", json!("yes")),
    ] {
        let mut args = json!({ "tab_id": "t1" });
        args[key] = value;
        let result = tool(&server, "screenshot", args.clone()).await;
        assert_eq!(result["isError"], true, "{args}");
    }
    assert_eq!(calls(&mock).len(), 3);
}

#[tokio::test]
async fn tool_screenshot_unchanged_sends_no_image() {
    let (_, server) = server_with(MockBackend {
        screenshot_unchanged: true,
        ..Default::default()
    });
    let args = json!({ "tab_id": "t1", "skip_if_unchanged": true });
    let result = tool(&server, "screenshot", args).await;
    assert_eq!(result["isError"], false);
    assert_eq!(text_json(&result), json!({ "unchanged": true }));
}

#[tokio::test]
async fn tool_name_session() {
    let (mock, server) = server();
    let args = json!({ "tab_id": "t1", "name": "price check", "agent": "claude" });
    let working = tool(&server, "name_session", args).await;
    assert_eq!(
        text_json(&working),
        json!({ "mode": "working", "label": "claude · price check", "session": "price check" })
    );
    let args = json!({ "tab_id": "t1", "name": "done", "mode": "idle" });
    let idle = tool(&server, "name_session", args).await;
    assert_eq!(text_json(&idle)["mode"], "idle");
    assert_eq!(calls(&mock).len(), 2);
    assert!(calls(&mock)[0].starts_with("set_collab_state t1 "));

    for bad in [
        json!({ "name": "x" }),
        json!({ "tab_id": "t1" }),
        json!({ "tab_id": "t1", "name": "x", "mode": "needs_human" }),
    ] {
        assert_eq!(tool(&server, "name_session", bad).await["isError"], true);
    }
    assert_eq!(calls(&mock).len(), 2);
}

#[tokio::test]
async fn tool_request_human_help() {
    let (mock, server) = server();
    let args = json!({ "tab_id": "t1", "reason": "enter the code", "kind": "2fa" });
    let result = tool(&server, "request_human_help", args).await;
    let body = text_json(&result);
    assert_eq!(body["status"], "awaiting_human");
    assert_eq!(body["state"]["mode"], "needs_human");
    assert_eq!(body["state"]["reason"], "enter the code");
    assert!(calls(&mock)[0].starts_with("set_collab_state t1 "));

    for bad in [
        json!({ "tab_id": "t1" }),
        json!({ "reason": "r" }),
        json!({ "tab_id": "t1", "reason": "r", "kind": "other" }),
    ] {
        let result = tool(&server, "request_human_help", bad).await;
        assert_eq!(result["isError"], true);
    }
    assert_eq!(calls(&mock).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn tool_wait() {
    for (key, value, by) in [("text", "hit", "text"), ("selector", "#ok", "selector")] {
        let (mock, server) = server_with(MockBackend {
            misses: Mutex::new(2),
            ..Default::default()
        });
        let mut args = json!({ "tab_id": "t1" });
        args[key] = json!(value);
        let result = tool(&server, "wait", args).await;
        assert_eq!(result["isError"], false);
        assert_eq!(text_json(&result), json!({ "matched": true, "by": by }));
        assert_eq!(calls(&mock).len(), 3);
    }
}

#[tokio::test(start_paused = true)]
async fn tool_wait_times_out_and_rejects_bad_input() {
    let (mock, server) = server();
    let args = json!({ "tab_id": "t1", "selector": ".absent", "timeout_ms": 999_999 });
    let result = tool(&server, "wait", args).await;
    assert_eq!(result["isError"], true);
    assert_eq!(
        text_json(&result),
        json!({ "matched": false, "timeout_ms": 30_000 })
    );

    let polled = calls(&mock).len();
    for bad in [
        json!({ "tab_id": "t1" }),
        json!({ "tab_id": "t1", "text": "" }),
        json!({ "tab_id": "t1", "text": "a", "timeout_ms": "1" }),
    ] {
        assert_eq!(tool(&server, "wait", bad).await["isError"], true);
    }
    assert_eq!(calls(&mock).len(), polled);
}

#[tokio::test]
async fn tool_wait_stops_on_script_error() {
    let (mock, server) = server_with(MockBackend {
        not_ok: true,
        ..Default::default()
    });
    let args = json!({ "tab_id": "t1", "selector": "[" });
    let result = tool(&server, "wait", args).await;
    assert_eq!(result["isError"], true);
    assert_eq!(text_json(&result)["error"], "boom");
    assert_eq!(calls(&mock).len(), 1);
}

#[tokio::test]
async fn tool_proactive_inspect() {
    let (mock, server) = server();
    let quiet = tool(&server, "proactive_inspect", json!({ "tab_id": "t1" })).await;
    assert_eq!(quiet["isError"], false);
    assert_eq!(text_json(&quiet)["suggestion"], Value::Null);

    let args = json!({ "tab_id": "t1", "scene_hint": "form_page", "has_form": true });
    let form = tool(&server, "proactive_inspect", args).await;
    assert_eq!(text_json(&form)["suggestion"]["kind"], "form_autofill");

    let missing = tool(&server, "proactive_inspect", json!({ "tab_id": "t9" })).await;
    assert_eq!(text(&missing), "tab not found: t9");
    assert_eq!(calls(&mock).len(), 3);
}

#[tokio::test]
async fn tool_pdf() {
    let (mock, server) = server();
    let result = tool(&server, "pdf", json!({ "tab_id": "t1" })).await;
    let resource = &result["content"][0]["resource"];
    assert_eq!(result["content"][0]["type"], "resource");
    assert_eq!(resource["mimeType"], "application/pdf");
    assert_eq!(resource["blob"], "JVBERg==");

    let args = json!({ "tab_id": "t1", "landscape": true, "print_background": false });
    tool(&server, "pdf", args).await;
    assert_eq!(
        calls(&mock),
        ["print_pdf t1 false true", "print_pdf t1 true false"]
    );
}

#[tokio::test]
async fn tool_discard_tabs() {
    let (mock, server) = server();
    let result = tool(&server, "discard_tabs", json!({ "keep_tab_ids": ["t1"] })).await;
    assert_eq!(
        text_json(&result),
        json!({ "discarded_tabs": ["t3"], "skipped_tabs": ["t1"] })
    );
    for bad in [json!("t1"), json!([1])] {
        let args = json!({ "keep_tab_ids": bad });
        assert_eq!(tool(&server, "discard_tabs", args).await["isError"], true);
    }
    tool(&server, "discard_tabs", json!({})).await;
    assert_eq!(
        calls(&mock),
        [
            r#"discard_inactive_tabs ["t1"]"#,
            "discard_inactive_tabs []"
        ]
    );
}

#[tokio::test]
async fn tool_tracker_block() {
    let (mock, server) = server();
    let off = tool(&server, "tracker_block", json!({ "enabled": false })).await;
    assert_eq!(text_json(&off)["enabled"], false);
    let stats = tool(&server, "tracker_block", json!({})).await;
    assert_eq!(text_json(&stats)["blocked_requests"], 7);
    assert_eq!(calls(&mock), ["set_tracker_blocking false", "block_stats"]);

    let bad = tool(&server, "tracker_block", json!({ "enabled": "yes" })).await;
    assert_eq!(bad["isError"], true);
    assert_eq!(calls(&mock).len(), 2);
}

#[tokio::test]
async fn tool_load_mode() {
    let (mock, server) = server();
    let initial = tool(&server, "load_mode", json!({})).await;
    assert_eq!(initial["isError"], false);
    assert_eq!(text_json(&initial), json!({ "mode": "standard" }));

    for mode in ["turbo", "standard"] {
        let set = tool(&server, "load_mode", json!({ "mode": mode })).await;
        assert_eq!(set["isError"], false);
        assert_eq!(text_json(&set), json!({ "mode": mode }));
        let get = tool(&server, "load_mode", json!({})).await;
        assert_eq!(text_json(&get), json!({ "mode": mode }));
    }
    assert_eq!(
        calls(&mock),
        [
            "load_mode",
            "set_load_mode Turbo",
            "load_mode",
            "set_load_mode Standard",
            "load_mode",
        ]
    );
}

#[tokio::test]
async fn tool_load_mode_rejects_invalid_mode() {
    let (mock, server) = server();
    for mode in ["fast", "Turbo", ""] {
        let bad = tool(&server, "load_mode", json!({ "mode": mode })).await;
        assert_eq!(bad["isError"], true, "{mode}");
        assert_eq!(
            text(&bad),
            format!("invalid mode '{mode}': expected standard or turbo")
        );
    }
    let bad = tool(&server, "load_mode", json!({ "mode": true })).await;
    assert_eq!(bad["isError"], true);
    assert!(text(&bad).contains("'mode' must be a string"));
    assert!(calls(&mock).is_empty());
}

#[tokio::test]
async fn tool_moe_router() {
    let (mock, server) = server();
    let initial = tool(&server, "moe_router", json!({})).await;
    assert_eq!(initial["isError"], false);
    assert_eq!(text_json(&initial), json!({ "mode": "auto_moe" }));

    for mode in ["pure_locked", "auto_moe"] {
        let set = tool(&server, "moe_router", json!({ "mode": mode })).await;
        assert_eq!(set["isError"], false);
        assert_eq!(text_json(&set), json!({ "mode": mode }));
        let get = tool(&server, "moe_router", json!({})).await;
        assert_eq!(text_json(&get), json!({ "mode": mode }));
    }

    for (expert, label) in [
        ("pure", "Pure"),
        ("media", "Media"),
        ("social", "Social"),
        ("agent_turbo", "Turbo"),
    ] {
        let applied = tool(
            &server,
            "moe_router",
            json!({ "tab_id": "t1", "expert": expert }),
        )
        .await;
        assert_eq!(applied["isError"], false, "{expert}");
        assert_eq!(
            text_json(&applied),
            json!({
                "mode": "auto_moe",
                "tab_id": "t1",
                "expert": expert,
                "badge_label": label,
            })
        );
    }

    let combined = tool(
        &server,
        "moe_router",
        json!({ "mode": "pure_locked", "tab_id": "t1", "expert": "social" }),
    )
    .await;
    assert_eq!(combined["isError"], false);
    assert_eq!(
        text_json(&combined),
        json!({
            "mode": "pure_locked",
            "tab_id": "t1",
            "expert": "social",
            "badge_label": "Social",
        })
    );

    assert_eq!(
        calls(&mock),
        [
            "router_mode",
            "set_router_mode PureLocked",
            "router_mode",
            "set_router_mode AutoMoe",
            "router_mode",
            "router_mode",
            "apply_tab_expert t1 Pure",
            "router_mode",
            "apply_tab_expert t1 Media",
            "router_mode",
            "apply_tab_expert t1 Social",
            "router_mode",
            "apply_tab_expert t1 AgentTurbo",
            "set_router_mode PureLocked",
            "apply_tab_expert t1 Social",
        ]
    );
}

#[tokio::test]
async fn tool_moe_router_rejects_invalid_input() {
    let (mock, server) = server();
    for mode in ["fast", "AutoMoe", ""] {
        let bad = tool(&server, "moe_router", json!({ "mode": mode })).await;
        assert_eq!(bad["isError"], true, "{mode}");
        assert_eq!(
            text(&bad),
            format!("invalid mode '{mode}': expected auto_moe or pure_locked")
        );
    }
    for expert in ["video", "Social", ""] {
        let bad = tool(
            &server,
            "moe_router",
            json!({ "tab_id": "t1", "expert": expert }),
        )
        .await;
        assert_eq!(bad["isError"], true, "{expert}");
        assert_eq!(
            text(&bad),
            format!("invalid expert '{expert}': expected pure, media, social or agent_turbo")
        );
    }
    let missing_tab = tool(&server, "moe_router", json!({ "expert": "social" })).await;
    assert_eq!(missing_tab["isError"], true);
    assert_eq!(text(&missing_tab), "argument 'expert' requires 'tab_id'");

    let missing_expert = tool(&server, "moe_router", json!({ "tab_id": "t1" })).await;
    assert_eq!(missing_expert["isError"], true);
    assert_eq!(text(&missing_expert), "argument 'tab_id' requires 'expert'");

    for bad in [
        json!({ "mode": true }),
        json!({ "tab_id": "t1", "expert": 1 }),
        json!({ "mode": "pure_locked", "expert": "social" }),
    ] {
        assert_eq!(tool(&server, "moe_router", bad).await["isError"], true);
    }
    assert!(calls(&mock).is_empty());
}

#[tokio::test]
async fn backend_errors_become_tool_errors() {
    let (_, server) = server_with(MockBackend {
        fail: true,
        ..Default::default()
    });
    let t = json!({ "tab_id": "t9" });
    let cases = [
        ("tabs", json!({ "action": "list" })),
        ("tabs", json!({ "action": "new" })),
        ("tabs", json!({ "action": "close", "tab_id": "t9" })),
        ("navigate", json!({ "tab_id": "t9", "url": "u" })),
        ("snapshot", t.clone()),
        (
            "act",
            json!({ "tab_id": "t9", "kind": "press", "key": "a" }),
        ),
        ("read", t.clone()),
        ("grep", json!({ "tab_id": "t9", "query": "q" })),
        ("run", json!({ "tab_id": "t9", "js": "1" })),
        ("screenshot", t.clone()),
        ("name_session", json!({ "tab_id": "t9", "name": "n" })),
        (
            "request_human_help",
            json!({ "tab_id": "t9", "reason": "r" }),
        ),
        ("wait", json!({ "tab_id": "t9", "text": "q" })),
        ("wait", json!({ "tab_id": "t9", "selector": "a" })),
        ("proactive_inspect", t.clone()),
        ("pdf", t),
        ("discard_tabs", json!({})),
        ("tracker_block", json!({ "enabled": true })),
        ("tracker_block", json!({})),
        ("load_mode", json!({ "mode": "turbo" })),
        ("load_mode", json!({})),
        ("moe_router", json!({})),
        ("moe_router", json!({ "mode": "pure_locked" })),
        ("moe_router", json!({ "tab_id": "t9", "expert": "social" })),
    ];
    for (name, args) in cases {
        let result = tool(&server, name, args).await;
        assert_eq!(result["isError"], true, "{name}");
        assert_eq!(text(&result), "tab not found: t9", "{name}");
    }
}

#[tokio::test]
async fn protocol_errors() {
    let (mock, server) = server();
    let cases = [
        (request("nope", json!({})), -32601),
        (request("tools/call", json!({ "name": "nope" })), -32602),
        (request("tools/call", json!({})), -32602),
        (
            request("tools/call", json!({ "name": "tabs", "arguments": [] })),
            -32602,
        ),
        (request("ping", json!(5)), -32602),
        (json!({ "id": 1, "method": "ping" }), -32600),
        (
            json!({ "jsonrpc": "2.0", "id": {}, "method": "ping" }),
            -32600,
        ),
        (json!({ "jsonrpc": "2.0", "id": 1 }), -32600),
        (json!("ping"), -32600),
        (json!([]), -32600),
    ];
    for (message, code) in cases {
        let response = server.handle_request(message.clone()).await.unwrap();
        assert_eq!(response["error"]["code"], code, "{message}");
    }
    let client_response = json!({ "jsonrpc": "2.0", "id": 1, "result": {} });
    assert_eq!(server.handle_request(client_response).await, None);
    assert!(calls(&mock).is_empty());
}

#[tokio::test]
async fn batch() {
    let (_, server) = server();
    let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let response = server
        .handle_request(json!([request("ping", json!({})), note.clone()]))
        .await
        .unwrap();
    assert_eq!(response.as_array().unwrap().len(), 1);
    assert_eq!(server.handle_request(json!([note])).await, None);
}

#[tokio::test]
async fn stdio_framing() {
    let (_, server) = server();
    let mut input = Vec::new();
    input.extend_from_slice(b"not json\n\n\xff\xfe\n");
    input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\r\n");
    // Last message has no trailing newline.
    input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":\"a\",\"method\":\"ping\"}");

    let mut output = Vec::new();
    server.serve(input.as_slice(), &mut output).await.unwrap();

    let output = String::from_utf8(output).unwrap();
    assert!(output.ends_with('\n'));
    let responses: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses.len(), 3);
    assert_eq!(responses[0]["error"]["code"], -32700);
    assert_eq!(responses[1]["error"]["code"], -32700);
    assert_eq!(responses[2]["id"], "a");
}

#[tokio::test]
async fn tools_list_has_21_tools_with_unique_names() {
    let (_, server) = server();
    let response = server
        .handle_request(request("tools/list", json!({})))
        .await
        .unwrap();
    let tools = response["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 21);
    let mut names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 21);
    let vault_record = tools.iter().find(|t| t["name"] == "vault_record").unwrap();
    assert_eq!(
        vault_record["inputSchema"]["required"],
        json!(["kind", "record"])
    );
}

#[tokio::test]
async fn tool_safety_check_safe_action_needs_no_ticket() {
    let (mock, server) = server();
    let result = tool(
        &server,
        "safety_check",
        json!({ "url": "https://news.example.com", "action": "click", "target": "Next page" }),
    )
    .await;
    assert_eq!(result["isError"], false);
    let body = text_json(&result);
    assert_eq!(body["allowed"], true);
    assert_eq!(body["level"], "safe");
    assert_eq!(body["firewall_decision"], "auto_allowed");
    assert!(body["approval"].is_null());
    assert!(
        calls(&mock).is_empty(),
        "safety_check never touches the browser"
    );

    // Safe checks are not logged to the vault.
    let stats = text_json(&tool(&server, "vault_query", json!({ "kind": "stats" })).await);
    assert_eq!(stats["episodes"], 0);
}

#[tokio::test]
async fn tool_safety_check_payment_opens_ticket_and_masks() {
    let (_, server) = server();
    let result = tool(
        &server,
        "safety_check",
        json!({
            "url": "https://shop.example.com/cart?token=abc123",
            "action": "click",
            "target": "결제하기",
        }),
    )
    .await;
    assert_eq!(result["isError"], false);
    let raw = text(&result);
    assert!(!raw.contains("abc123"), "{raw}");
    let body = text_json(&result);
    assert_eq!(body["allowed"], false);
    assert_eq!(body["level"], "require_approval");
    assert!(body["firewall_decision"].is_null());
    assert!(body["verdict"]["categories"]
        .as_array()
        .unwrap()
        .contains(&json!("payment")));
    assert_eq!(body["approval"]["status"], "pending");
    assert!(body["approval"]["ticket_id"]
        .as_str()
        .unwrap()
        .starts_with("apr_"));
    assert!(body["instruction"]
        .as_str()
        .unwrap()
        .contains("request_human_help"));

    // The decision is logged as a Tier 0 firewall episode with masked data.
    let hits = text_json(
        &tool(
            &server,
            "vault_query",
            json!({ "episode_kind": "firewall_decision", "tags": ["payment"] }),
        )
        .await,
    );
    assert_eq!(hits["count"], 1);
    let episode = &hits["hits"][0]["episode"];
    assert_eq!(episode["title"], "firewall: approval required");
    assert_eq!(
        episode["url"],
        "https://shop.example.com/cart?token=[REDACTED]"
    );

    let no_ticket = text_json(
        &tool(
            &server,
            "safety_check",
            json!({ "action": "click", "target": "Delete forever", "request_approval": false }),
        )
        .await,
    );
    assert_eq!(no_ticket["level"], "require_approval");
    assert!(no_ticket["approval"].is_null());
}

#[tokio::test]
async fn tool_safety_check_blocks_and_never_echoes_passwords() {
    let (_, server) = server();
    let body = text_json(
        &tool(
            &server,
            "safety_check",
            json!({
                "url": "http://login.example.com",
                "action": "type",
                "target": "Password",
                "text": "hunter2-secret",
                "field_type": "password",
            }),
        )
        .await,
    );
    assert_eq!(body["level"], "block");
    assert_eq!(body["allowed"], false);
    assert!(body["approval"].is_null());
    assert_eq!(body["verdict"]["masked_text"], "[REDACTED_PASSWORD]");
    assert!(!body.to_string().contains("hunter2"));

    let account = text_json(
        &tool(
            &server,
            "safety_check",
            json!({ "url": "https://www.example.com", "action": "click", "target": "회원탈퇴" }),
        )
        .await,
    );
    assert_eq!(account["level"], "block");
}

#[tokio::test]
async fn tool_safety_check_rejects_bad_input() {
    let (_, server) = server();
    let empty = tool(&server, "safety_check", json!({})).await;
    assert_eq!(empty["isError"], true);
    assert!(text(&empty).contains("at least one"));
    let bad = tool(&server, "safety_check", json!({ "url": 5 })).await;
    assert_eq!(bad["isError"], true);
    assert!(text(&bad).contains("'url' must be a string"));
    let bad_flag = tool(
        &server,
        "safety_check",
        json!({ "url": "https://x.example.com", "request_approval": "yes" }),
    )
    .await;
    assert_eq!(bad_flag["isError"], true);
}

#[tokio::test]
async fn tool_vault_record_and_query_episodes() {
    let (mock, server) = server();
    let session = tool(
        &server,
        "vault_record",
        json!({
            "kind": "session",
            "record": {
                "session_id": "s1",
                "started_at": "2026-12-15T08:00:00Z",
                "pilot_mode": "dual_pilot",
                "expert_kind": "media",
                "primary_category": "video",
                "active_tab_count": 2,
            },
        }),
    )
    .await;
    assert_eq!(session["isError"], false, "{}", text(&session));
    assert_eq!(text_json(&session)["stored"]["pilot_mode"], "dual_pilot");

    let recorded = tool(
        &server,
        "vault_record",
        json!({
            "kind": "episode",
            "record": {
                "session_id": "s1",
                "kind": "observation",
                "title": "Invoice from billing@vendor.example.com",
                "content": "card 4111 1111 1111 1111, call 010-1234-5678",
                "tags": ["Finance"],
                "url": "https://vendor.example.com/inv?access_token=zz",
                "recorded_at": "2026-12-15T09:00:00Z",
            },
        }),
    )
    .await;
    assert_eq!(recorded["isError"], false, "{}", text(&recorded));
    let raw = text(&recorded);
    for leaked in ["billing@", "4111", "010-1234", "access_token=zz"] {
        assert!(!raw.contains(leaked), "{leaked} in {raw}");
    }
    let stored = &text_json(&recorded)["stored"];
    assert_eq!(stored["episode_id"], "ep_00000001");
    assert_eq!(stored["tags"], json!(["finance"]));

    tool(
        &server,
        "vault_record",
        json!({ "kind": "episode", "record": { "title": "Grocery list", "content": "milk" } }),
    )
    .await;

    let hits = text_json(
        &tool(
            &server,
            "vault_query",
            json!({ "text": "invoice", "session_id": "s1", "limit": 5 }),
        )
        .await,
    );
    assert_eq!(hits["count"], 1);
    assert_eq!(hits["hits"][0]["episode"]["kind"], "observation");

    let all = text_json(&tool(&server, "vault_query", json!({})).await);
    assert_eq!(all["count"], 2);

    let one = text_json(
        &tool(
            &server,
            "vault_query",
            json!({ "kind": "episode", "episode_id": "ep_00000002" }),
        )
        .await,
    );
    assert_eq!(one["title"], "Grocery list");

    let ended = tool(
        &server,
        "vault_record",
        json!({ "kind": "end_session", "record": { "session_id": "s1", "ended_at": "2026-12-15T10:00:00Z" } }),
    )
    .await;
    assert_eq!(
        text_json(&ended)["stored"]["ended_at"],
        "2026-12-15T10:00:00Z"
    );

    let s = text_json(
        &tool(
            &server,
            "vault_query",
            json!({ "kind": "session", "session_id": "s1" }),
        )
        .await,
    );
    assert_eq!(s["session"]["primary_category"], "video");
    assert!(
        calls(&mock).is_empty(),
        "vault tools never touch the browser"
    );
}

#[tokio::test]
async fn tool_vault_signals_recipes_delegations_and_export() {
    let (_, server) = server();
    let ok = |r: &Value| assert_eq!(r["isError"], false, "{}", text(r));
    ok(&tool(
        &server,
        "vault_record",
        json!({ "kind": "session", "record": {
            "session_id": "s1", "started_at": "2026-12-15T08:00:00Z",
            "primary_category": "expense", "active_tab_count": 1 } }),
    )
    .await);
    ok(&tool(
        &server,
        "vault_record",
        json!({ "kind": "attention", "record": {
            "session_id": "s1", "category": "video", "host_hash": "www.youtube.com",
            "active_dwell_ms": 900, "passive_dwell_ms": 100, "media_play_ms": 900,
            "scroll_depth_pct": 50.0, "interaction_count": 2, "interruption_count": 0,
            "recorded_at": "2026-12-15T08:10:00Z" } }),
    )
    .await);
    let transition = tool(
        &server,
        "vault_record",
        json!({ "kind": "transition", "record": {
            "session_id": "s1", "from_category": "news", "to_category": "video",
            "from_host_hash": "news.example.com", "to_host_hash": "youtube.com",
            "dwell_before_ms": 3000, "occurred_at": "2026-12-15T08:09:00Z" } }),
    )
    .await;
    ok(&transition);
    assert!(text_json(&transition)["stored"]["to_host_hash"]
        .as_str()
        .unwrap()
        .starts_with("h_"));

    let recipe = tool(
        &server,
        "vault_record",
        json!({ "kind": "recipe", "record": {
            "recipe_id": "r1", "name": "Weekly expense for kim@corp.example.com",
            "category": "expense", "target_host_pattern": "https://erp.corp.example.com/f?sid=1",
            "steps": [{ "action_kind": "click", "target_selector": "button#submit", "requires_approval": true }] } }),
    )
    .await;
    ok(&recipe);
    assert_eq!(
        text_json(&recipe)["stored"]["name"],
        "Weekly expense for [REDACTED_EMAIL]"
    );
    let run = tool(
        &server,
        "vault_record",
        json!({ "kind": "recipe_run", "record": { "recipe_id": "r1", "success": true, "elapsed_ms": 800 } }),
    )
    .await;
    ok(&run);
    assert_eq!(text_json(&run)["stored"]["run_count"], 1);

    ok(&tool(
        &server,
        "vault_record",
        json!({ "kind": "delegation", "record": {
            "session_id": "s1", "recipe_id": "r1", "task_category": "expense",
            "host_pattern": "erp.corp.example.com", "status": "completed",
            "firewall_decision": "human_approved", "steps_count": 1, "elapsed_ms": 800,
            "saved_estimate_ms": 60000, "occurred_at": "2026-12-15T08:20:00Z" } }),
    )
    .await);

    let immersion = text_json(&tool(&server, "vault_query", json!({ "kind": "immersion" })).await);
    assert_eq!(immersion["scores"][0]["category"], "video");
    assert_eq!(immersion["scores"][0]["active_ratio"], 0.9);

    let delegations = text_json(
        &tool(
            &server,
            "vault_query",
            json!({ "kind": "delegations", "session_id": "s1" }),
        )
        .await,
    );
    assert_eq!(delegations["count"], 1);
    assert_eq!(
        delegations["delegations"][0]["firewall_decision"],
        "human_approved"
    );
    let recipes = text_json(&tool(&server, "vault_query", json!({ "kind": "recipes" })).await);
    assert_eq!(recipes["count"], 1);

    let export = tool(
        &server,
        "vault_query",
        json!({ "kind": "shareable_export" }),
    )
    .await;
    ok(&export);
    let raw = text(&export);
    assert!(
        !raw.contains("kim@") && !raw.contains("erp.") && !raw.contains("r1"),
        "{raw}"
    );
    let export = text_json(&export);
    assert_eq!(export["privacy_tier"], "anonymized_shareable");
    assert_eq!(
        export["patterns"][0]["generalized_host_pattern"],
        "*.example.com"
    );

    let stats = text_json(&tool(&server, "vault_query", json!({ "kind": "stats" })).await);
    assert_eq!(stats["persistent"], false);
    assert_eq!(stats["delegation_events"], 1);
}

#[tokio::test]
async fn tool_vault_errors_are_tool_errors() {
    let (_, server) = server();
    for (name, args, needle) in [
        ("vault_record", json!({ "record": {} }), "'kind'"),
        ("vault_record", json!({ "kind": "episode" }), "'record'"),
        (
            "vault_record",
            json!({ "kind": "episode", "record": [] }),
            "must be an object",
        ),
        (
            "vault_record",
            json!({ "kind": "bogus", "record": {} }),
            "invalid kind",
        ),
        (
            "vault_record",
            json!({ "kind": "episode", "record": { "content": "x" } }),
            "invalid episode",
        ),
        (
            "vault_record",
            json!({ "kind": "episode", "record": { "title": "x", "session_id": "nope" } }),
            "FOREIGN KEY",
        ),
        (
            "vault_record",
            json!({ "kind": "attention", "record": { "session_id": "nope" } }),
            "invalid attention",
        ),
        (
            "vault_record",
            json!({ "kind": "recipe_run", "record": { "recipe_id": "nope", "success": true } }),
            "not found",
        ),
        (
            "vault_record",
            json!({ "kind": "recipe_run", "record": { "recipe_id": "r" } }),
            "success",
        ),
        ("vault_query", json!({ "kind": "bogus" }), "invalid kind"),
        ("vault_query", json!({ "kind": "episode" }), "'episode_id'"),
        (
            "vault_query",
            json!({ "kind": "episode", "episode_id": "ep_9" }),
            "not found",
        ),
        (
            "vault_query",
            json!({ "kind": "session", "session_id": "nope" }),
            "not found",
        ),
        (
            "vault_query",
            json!({ "episode_kind": "bogus" }),
            "episode_kind",
        ),
        (
            "vault_query",
            json!({ "limit": "ten" }),
            "invalid episode query",
        ),
        (
            "vault_query",
            json!({ "kind": "shareable_export", "min_runs": -1 }),
            "min_runs",
        ),
    ] {
        let result = tool(&server, name, args.clone()).await;
        assert_eq!(result["isError"], true, "{name} {args}");
        assert!(
            text(&result).contains(needle),
            "{name} {args}: {}",
            text(&result)
        );
    }
}

#[tokio::test]
async fn persistent_vault_survives_server_restart() {
    let dir = std::env::temp_dir().join(format!(
        "febeco-mcp-vault-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let path = dir.join("vault.json");
    {
        let server = McpServer::new(Arc::new(MockBackend::default()))
            .with_vault(Vault::open(&path).unwrap());
        let r = tool(
            &server,
            "vault_record",
            json!({ "kind": "episode", "record": { "title": "remember the rust talk" } }),
        )
        .await;
        assert_eq!(r["isError"], false);
    }
    let server = McpServer::new(Arc::new(MockBackend::default()))
        .with_vault(Vault::open(&path).unwrap())
        .with_firewall_policy(FirewallPolicy {
            blocked_domains: vec!["blocked.example".into()],
            ..FirewallPolicy::default()
        });
    let hits = text_json(&tool(&server, "vault_query", json!({ "text": "rust" })).await);
    assert_eq!(hits["count"], 1);
    let stats = text_json(&tool(&server, "vault_query", json!({ "kind": "stats" })).await);
    assert_eq!(stats["persistent"], true);
    let blocked = text_json(
        &tool(
            &server,
            "safety_check",
            json!({ "url": "https://blocked.example", "action": "navigate" }),
        )
        .await,
    );
    assert_eq!(blocked["level"], "block");
    let _ = std::fs::remove_dir_all(&dir);
}
