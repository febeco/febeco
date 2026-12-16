//! Screenshot options, PDF, collab state and tab discarding against a fake
//! DevTools endpoint (no Chrome needed).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use febeco_contracts::{
    BrowserBackend, CollabMode, CollabState, FebecoError, PdfOptions, ScreenshotFormat,
    ScreenshotOptions,
};
use febeco_engine::CdpEngine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;

/// Page ids listed by the fake browser. New tabs take them in order; any left
/// over belong to the "user".
const PAGES: [&str; 3] = ["A", "B", "U"];

#[derive(Default)]
struct State {
    /// (page id, method, params)
    cdp: Vec<(String, String, Value)>,
    created: usize,
    /// Image returned by the next captures.
    frame: Vec<u8>,
    /// Pages reporting that they are visible or playing media.
    in_use: Vec<&'static str>,
    /// Scripts containing this never get an answer.
    hang: Option<&'static str>,
    /// `nodes` of `Accessibility.getFullAXTree`.
    ax: Vec<Value>,
    /// URL and loader id of the main frame.
    frame_url: &'static str,
    loader: &'static str,
}

impl State {
    fn calls(&self, page: &str, method: &str) -> Vec<Value> {
        self.cdp
            .iter()
            .filter(|(p, m, _)| p == page && m == method)
            .map(|(_, _, params)| params.clone())
            .collect()
    }

    fn lifecycle(&self, page: &str) -> Vec<String> {
        self.calls(page, "Page.setWebLifecycleState")
            .iter()
            .map(|p| p["state"].as_str().unwrap().to_string())
            .collect()
    }

    /// The `enabled` flag of the latest focus emulation call.
    fn focus(&self, page: &str) -> Value {
        let calls = self.calls(page, "Emulation.setFocusEmulationEnabled");
        calls.last().expect("never set")["enabled"].clone()
    }
}

type Shared = Arc<Mutex<State>>;

fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// PNG header of the given size; `tag` tells frames apart.
fn png(width: u32, height: u32, tag: u8) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    out.extend(width.to_be_bytes());
    out.extend(height.to_be_bytes());
    out.push(tag);
    out
}

async fn serve_http(mut socket: TcpStream, port: u16) {
    let mut buf = [0u8; 4096];
    let n = socket.read(&mut buf).await.unwrap();
    let request = String::from_utf8_lossy(&buf[..n]);
    let path = request.split_whitespace().nth(1).unwrap();
    let ws = |page: &str| format!("ws://127.0.0.1:{port}/devtools/{page}");
    let body = match path {
        "/json/list" => json!(PAGES.map(|id| json!({
            "id": id, "type": "page", "title": id, "url": "http://site/",
            "webSocketDebuggerUrl": ws(id),
        }))),
        _ => json!({ "webSocketDebuggerUrl": ws("browser") }),
    }
    .to_string();
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(reply.as_bytes()).await.unwrap();
}

async fn serve_cdp(socket: TcpStream, page: String, state: Shared) {
    let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
    while let Some(Ok(message)) = ws.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        let request: Value = serde_json::from_str(&text).unwrap();
        let method = request["method"].as_str().unwrap().to_string();
        let params = request["params"].clone();
        let result = {
            let mut state = state.lock().unwrap();
            state
                .cdp
                .push((page.clone(), method.clone(), params.clone()));
            let expression = params["expression"].as_str().unwrap_or("");
            if state.hang.is_some_and(|h| expression.contains(h)) {
                continue;
            }
            match method.as_str() {
                "Target.createTarget" => {
                    state.created += 1;
                    json!({ "targetId": PAGES[state.created - 1] })
                }
                "Page.captureScreenshot" => json!({ "data": base64(&state.frame) }),
                "Accessibility.getFullAXTree" => json!({ "nodes": state.ax }),
                "Page.getFrameTree" => json!({ "frameTree": { "frame": {
                    "url": state.frame_url, "loaderId": state.loader,
                } } }),
                "Page.printToPDF" => json!({ "data": base64(b"%PDF-1.4 fake") }),
                "Page.getLayoutMetrics" => json!({ "cssVisualViewport": {
                    "pageX": 0, "pageY": 0, "clientWidth": 1000, "clientHeight": 500,
                } }),
                "Runtime.evaluate" if expression == "window.devicePixelRatio" => {
                    json!({ "result": { "value": 2 } })
                }
                "Runtime.evaluate" if expression.contains("visibilityState") => {
                    let in_use = state.in_use.contains(&page.as_str());
                    json!({ "result": { "value": in_use } })
                }
                _ => json!({ "result": { "value": "complete" } }),
            }
        };
        let reply = json!({ "id": request["id"], "result": result });
        ws.send(Message::text(reply.to_string())).await.unwrap();
    }
}

async fn fake_chrome() -> (CdpEngine, Shared) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Shared::default();
    state.lock().unwrap().frame = png(800, 600, 0);
    let shared = state.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let state = shared.clone();
            tokio::spawn(async move {
                let mut head = [0u8; 4096];
                let n = socket.peek(&mut head).await.unwrap();
                let head = String::from_utf8_lossy(&head[..n]).into_owned();
                match head.strip_prefix("GET /devtools/") {
                    Some(rest) => {
                        let page = rest.split_whitespace().next().unwrap().to_string();
                        serve_cdp(socket, page, state).await;
                    }
                    None => serve_http(socket, port).await,
                }
            });
        }
    });
    (CdpEngine::connect(port).await.unwrap(), state)
}

fn skipping() -> ScreenshotOptions {
    ScreenshotOptions {
        skip_if_unchanged: true,
        ..ScreenshotOptions::default()
    }
}

#[tokio::test]
async fn screenshot_sends_format_quality_and_downscale() {
    let (engine, state) = fake_chrome().await;
    for (format, mime) in [
        (ScreenshotFormat::Png, "image/png"),
        (ScreenshotFormat::Jpeg, "image/jpeg"),
        (ScreenshotFormat::Webp, "image/webp"),
    ] {
        let opts = ScreenshotOptions {
            format,
            quality: 40,
            ..ScreenshotOptions::default()
        };
        let shot = engine.screenshot_with_options("U", opts).await.unwrap();
        assert_eq!(shot.mime_type, mime);
        assert_eq!((shot.width, shot.height), (800, 600));
        assert!(!shot.unchanged && !shot.bytes.is_empty());
    }
    let sent = state.lock().unwrap().calls("U", "Page.captureScreenshot");
    assert_eq!(
        sent,
        [
            json!({ "format": "png" }),
            json!({ "format": "jpeg", "quality": 40 }),
            json!({ "format": "webp", "quality": 40 }),
        ]
    );

    // The viewport is 1000 CSS pixels at ratio 2, so 2000 image pixels.
    let narrow = |max_width| ScreenshotOptions {
        max_width: Some(max_width),
        ..ScreenshotOptions::default()
    };
    for max_width in [500, 4000] {
        engine
            .screenshot_with_options("U", narrow(max_width))
            .await
            .unwrap();
    }
    let sent = state.lock().unwrap().calls("U", "Page.captureScreenshot");
    assert_eq!(sent[3]["clip"]["scale"], 0.25);
    assert!(sent[4].get("clip").is_none());

    let zero = engine.screenshot_with_options("U", narrow(0)).await;
    assert!(matches!(zero, Err(FebecoError::Protocol(_))), "{zero:?}");
}

#[tokio::test]
async fn identical_frames_are_skipped_per_tab() {
    let (engine, state) = fake_chrome().await;
    let shoot = |tab, opts| engine.screenshot_with_options(tab, opts);

    let first = shoot("A", skipping()).await.unwrap();
    assert!(!first.unchanged && !first.bytes.is_empty());
    let same = shoot("A", skipping()).await.unwrap();
    assert!(same.unchanged && same.bytes.is_empty());
    assert_eq!((same.width, same.height), (800, 600));
    // The cache belongs to the tab.
    assert!(!shoot("B", skipping()).await.unwrap().unchanged);
    // Without the option the bytes always come back.
    let plain = shoot("A", ScreenshotOptions::default()).await.unwrap();
    assert!(!plain.unchanged && !plain.bytes.is_empty());

    state.lock().unwrap().frame = png(800, 600, 1);
    let changed = shoot("A", skipping()).await.unwrap();
    assert!(!changed.unchanged && !changed.bytes.is_empty());
    assert!(shoot("A", skipping()).await.unwrap().unchanged);
}

#[tokio::test]
async fn print_pdf_returns_the_document() {
    let (engine, state) = fake_chrome().await;
    let opts = PdfOptions {
        landscape: true,
        print_background: false,
    };
    let pdf = engine.print_pdf("U", opts).await.unwrap();
    assert_eq!(pdf, b"%PDF-1.4 fake");
    assert_eq!(
        state.lock().unwrap().calls("U", "Page.printToPDF"),
        [json!({ "landscape": true, "printBackground": false })]
    );
}

#[tokio::test]
async fn collab_state_is_injected_into_the_page() {
    let (engine, state) = fake_chrome().await;
    let wanted = CollabState {
        mode: CollabMode::NeedsHuman,
        label: "say \"hi\" </script>".into(),
        reason: Some("captcha".into()),
        session: None,
    };
    let applied = engine.set_collab_state("U", wanted.clone()).await.unwrap();
    assert_eq!(applied, wanted);

    let sent = state.lock().unwrap().calls("U", "Runtime.evaluate");
    let expression = sent.last().unwrap()["expression"].as_str().unwrap();
    let after_prefix = expression
        .strip_prefix("void ((window.__FEBECO_COLLAB_STATUS__ = ")
        .unwrap();
    let json = after_prefix
        .split("), (window.__FEBECO_CONTROL__")
        .next()
        .unwrap();
    assert_eq!(serde_json::from_str::<CollabState>(json).unwrap(), wanted);
    assert!(expression.contains("window.__FEBECO_CONTROL__ = 'user'"));

    let missing = engine.set_collab_state("nope", wanted).await;
    assert!(
        matches!(missing, Err(FebecoError::TabNotFound(_))),
        "{missing:?}"
    );
}

#[tokio::test]
async fn discard_freezes_only_idle_unkept_agent_tabs() {
    let (engine, state) = fake_chrome().await;
    let a = engine.new_tab(None, true).await.unwrap().id;
    let b = engine.new_tab(None, true).await.unwrap().id;
    engine.run_script("U", "1").await.unwrap();
    let keep = std::slice::from_ref(&b);

    let report = engine.discard_inactive_tabs(keep).await.unwrap();
    assert_eq!(report.discarded_tabs, ["A"]);
    assert_eq!(report.skipped_tabs, ["B", "U"]);
    {
        let state = state.lock().unwrap();
        assert_eq!(state.lifecycle("A"), ["frozen"]);
        assert!(state.lifecycle("B").is_empty() && state.lifecycle("U").is_empty());
        assert_eq!(state.focus("A"), false);
    }

    // Already frozen: left alone.
    let again = engine.discard_inactive_tabs(keep).await.unwrap();
    assert!(again.discarded_tabs.is_empty());

    // The next use thaws the tab first, once.
    engine.run_script(&a, "'use'").await.unwrap();
    engine.run_script(&a, "'use'").await.unwrap();
    let state = state.lock().unwrap();
    assert_eq!(state.lifecycle("A"), ["frozen", "active"]);
    assert_eq!(state.focus("A"), true);
    let position = |key: &str, value: &str| {
        state
            .cdp
            .iter()
            .position(|(_, _, p)| p[key] == value)
            .unwrap()
    };
    assert!(position("state", "active") < position("expression", "'use'"));
}

#[tokio::test]
async fn discard_leaves_tabs_in_front_or_playing_alone() {
    let (engine, state) = fake_chrome().await;
    engine.new_tab(None, true).await.unwrap();
    state.lock().unwrap().in_use = vec!["A"];
    let report = engine.discard_inactive_tabs(&[]).await.unwrap();
    assert!(report.discarded_tabs.is_empty());
    assert_eq!(report.skipped_tabs, PAGES);
    let state = state.lock().unwrap();
    assert!(state.lifecycle("A").is_empty());
    assert_eq!(state.focus("A"), true, "not restored");
}

#[tokio::test]
async fn discard_skips_a_tab_with_an_operation_in_flight() {
    let (engine, state) = fake_chrome().await;
    let a = engine.new_tab(None, true).await.unwrap().id;
    state.lock().unwrap().hang = Some("forever");
    let discard = async {
        while state
            .lock()
            .unwrap()
            .calls("A", "Runtime.evaluate")
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        engine.discard_inactive_tabs(&[]).await.unwrap()
    };
    let report = tokio::select! {
        _ = engine.run_script(&a, "forever") => panic!("the script should still be running"),
        report = discard => report,
    };
    assert!(report.discarded_tabs.is_empty());
    assert!(state.lock().unwrap().lifecycle("A").is_empty());
}

fn ax_node(backend: i64, role: &str, name: &str) -> Value {
    json!({
        "nodeId": format!("n{backend}"),
        "backendDOMNodeId": backend,
        "role": { "value": role },
        "name": { "value": name },
    })
}

fn ax_tree(children: Vec<Value>) -> Vec<Value> {
    let ids: Vec<Value> = children.iter().map(|c| c["nodeId"].clone()).collect();
    let mut nodes = vec![json!({
        "nodeId": "root", "backendDOMNodeId": 1,
        "role": { "value": "RootWebArea" }, "name": { "value": "" },
        "childIds": ids,
    })];
    nodes.extend(children);
    nodes
}

#[tokio::test]
async fn snapshot_delta_keeps_refs_and_reports_changes() {
    let (engine, state) = fake_chrome().await;
    {
        let mut state = state.lock().unwrap();
        state.frame_url = "http://site/";
        state.loader = "L1";
        state.ax = ax_tree(vec![
            ax_node(10, "button", "Save"),
            ax_node(11, "link", "Home"),
            ax_node(12, "textbox", "Query"),
        ]);
    }
    // No baseline yet: the caller takes a full snapshot.
    assert_eq!(engine.snapshot_delta("A").await.unwrap(), None);

    let full = engine.snapshot("A").await.unwrap();
    let refs: Vec<_> = full.nodes.iter().map(|n| n.ref_id.as_str()).collect();
    assert_eq!(refs, ["e1", "e2", "e3"]);

    let quiet = engine.snapshot_delta("A").await.unwrap().unwrap();
    assert!(quiet.starts_with("mode: delta\ntab: A\n"), "{quiet}");
    assert!(quiet.contains("added: 0 removed: 0 changed: 0"), "{quiet}");
    assert!(quiet.ends_with("no visible changes"), "{quiet}");

    // A node is inserted before the others, one is renamed and one removed.
    state.lock().unwrap().ax = ax_tree(vec![
        ax_node(20, "button", "New"),
        ax_node(10, "button", "Saved"),
        ax_node(12, "textbox", "Query"),
    ]);
    let delta = engine.snapshot_delta("A").await.unwrap().unwrap();
    assert!(delta.contains("url: \"http://site/\""), "{delta}");
    assert!(delta.contains("added: 1 removed: 1 changed: 1"), "{delta}");
    // Surviving nodes keep their refs; the new one takes the next free ref.
    assert!(delta.contains("+ [e4] button \"New\""), "{delta}");
    assert!(delta.contains("- [e2]"), "{delta}");
    assert!(delta.contains("~ [e1] button \"Saved\""), "{delta}");
    assert!(!delta.contains("[e3]"), "{delta}");

    // Repeating finds nothing new and does not renumber.
    let again = engine.snapshot_delta("A").await.unwrap().unwrap();
    assert!(again.ends_with("no visible changes"), "{again}");
    state.lock().unwrap().ax = ax_tree(vec![
        ax_node(20, "button", "New"),
        ax_node(10, "button", "Saved"),
        ax_node(12, "textbox", "Query"),
        ax_node(30, "link", "More"),
    ]);
    let grown = engine.snapshot_delta("A").await.unwrap().unwrap();
    assert!(grown.contains("added: 1 removed: 0 changed: 0"), "{grown}");
    assert!(grown.contains("+ [e5] link \"More\""), "{grown}");
}
