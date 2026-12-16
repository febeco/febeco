//! `LoadMode` and media boost behaviour against a fake DevTools endpoint (no Chrome needed).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use febeco_contracts::{BrowserBackend, LoadMode};
use febeco_engine::{
    blocked_url_patterns, media_boost_url_patterns, turbo_blocked_url_patterns, CdpEngine,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;

const ENABLES: [&str; 4] = [
    "Page.enable",
    "DOM.enable",
    "Network.enable",
    "Emulation.setFocusEmulationEnabled",
];

#[derive(Default)]
struct Log {
    http: Vec<String>,
    cdp: Vec<(String, Value)>,
}

impl Log {
    fn lists(&self) -> usize {
        self.http.iter().filter(|p| *p == "/json/list").count()
    }

    fn ready_checks(&self) -> usize {
        self.cdp
            .iter()
            .filter(|(_, p)| p["expression"] == "document.readyState")
            .count()
    }

    /// Parameters of every call of `method`, in order.
    fn calls(&self, method: &str) -> Vec<Value> {
        self.cdp
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, p)| p.clone())
            .collect()
    }

    fn last_blocked(&self) -> Vec<String> {
        let (_, params) = self
            .cdp
            .iter()
            .rev()
            .find(|(m, _)| m == "Network.setBlockedURLs")
            .expect("no block list sent");
        serde_json::from_value(params["urls"].clone()).unwrap()
    }
}

type Shared = Arc<Mutex<Log>>;

async fn serve_http(mut socket: TcpStream, port: u16, log: Shared) {
    let mut buf = [0u8; 4096];
    let n = socket.read(&mut buf).await.unwrap();
    let request = String::from_utf8_lossy(&buf[..n]);
    let path = request.split_whitespace().nth(1).unwrap().to_string();
    let ws = format!("ws://127.0.0.1:{port}/devtools");
    let body = match path.as_str() {
        "/json/list" => json!([{
            "id": "T1", "type": "page", "title": "From list",
            "url": "http://listed/", "webSocketDebuggerUrl": ws,
        }]),
        _ => json!({ "webSocketDebuggerUrl": ws }),
    }
    .to_string();
    log.lock().unwrap().http.push(path);
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(reply.as_bytes()).await.unwrap();
}

/// Navigations fire `domContentEventFired` only and stay "interactive". A URL
/// containing `full` also loads; one containing `stale` first delivers the
/// previous document's load event while the new one is still loading.
async fn serve_cdp(socket: TcpStream, log: Shared, enables: usize) {
    let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
    let mut held = Vec::new();
    let mut states: Vec<&str> = Vec::new();
    let mut registrations = 0;
    while let Some(Ok(message)) = ws.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        let request: Value = serde_json::from_str(&text).unwrap();
        let method = request["method"].as_str().unwrap().to_string();
        let params = request["params"].clone();
        log.lock()
            .unwrap()
            .cdp
            .push((method.clone(), params.clone()));

        let mut events = Vec::new();
        let result = match method.as_str() {
            "Target.createTarget" => json!({ "targetId": "T1" }),
            "Page.addScriptToEvaluateOnNewDocument" => {
                registrations += 1;
                json!({ "identifier": format!("script-{registrations}") })
            }
            "Page.navigate" => {
                let url = params["url"].as_str().unwrap();
                states = vec!["interactive"];
                events.push("Page.domContentEventFired");
                if url.contains("full") {
                    states = vec!["complete"];
                    events.push("Page.loadEventFired");
                }
                if url.contains("stale") {
                    states = vec!["loading", "interactive"];
                    events.insert(0, "Page.loadEventFired");
                }
                json!({ "loaderId": "L" })
            }
            "Runtime.evaluate" => {
                let state = if states.len() > 1 {
                    states.remove(0)
                } else {
                    states.first().copied().unwrap_or("complete")
                };
                json!({ "result": { "value": state } })
            }
            _ => json!({}),
        };
        let reply = json!({ "id": request["id"], "result": result });

        // Answer the enable calls only once all `enables` of them are in flight.
        let replies = if ENABLES.contains(&method.as_str()) {
            held.push(reply);
            if held.len() < enables {
                continue;
            }
            std::mem::take(&mut held)
        } else {
            vec![reply]
        };
        for reply in replies {
            ws.send(Message::text(reply.to_string())).await.unwrap();
        }
        for event in events {
            let event = json!({ "method": event, "params": {} });
            ws.send(Message::text(event.to_string())).await.unwrap();
        }
    }
}

async fn fake_chrome() -> (u16, Shared) {
    fake_chrome_expecting(ENABLES.len()).await
}

/// `enables` is the number of enable calls an attach sends: all of `ENABLES` for
/// an agent tab, only the first two for a user tab.
async fn fake_chrome_expecting(enables: usize) -> (u16, Shared) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Shared::default();
    let shared = log.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let log = shared.clone();
            tokio::spawn(async move {
                let mut head = [0u8; 4096];
                let n = socket.peek(&mut head).await.unwrap();
                if head[..n].starts_with(b"GET /devtools") {
                    serve_cdp(socket, log, enables).await;
                } else {
                    serve_http(socket, port, log).await;
                }
            });
        }
    });
    (port, log)
}

/// Far below the 15 s load timeout and the 30 s call timeout.
async fn quickly<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("waited for something that never comes")
}

#[tokio::test]
async fn load_mode_changes_blocking_and_navigation() {
    let (port, log) = fake_chrome().await;
    let engine = CdpEngine::connect(port).await.unwrap();
    assert_eq!(engine.load_mode().await.unwrap(), LoadMode::Standard);

    // Hangs unless the four enable calls are pipelined.
    let tab = quickly(engine.new_tab(None, true)).await.unwrap();
    assert_eq!(log.lock().unwrap().last_blocked(), blocked_url_patterns());

    let loaded = quickly(engine.navigate(&tab.id, "http://site/full"))
        .await
        .unwrap();
    assert_eq!(loaded.title, "From list");

    let mode = engine.set_load_mode(LoadMode::Turbo).await.unwrap();
    assert_eq!(mode, LoadMode::Turbo);
    assert_eq!(engine.load_mode().await.unwrap(), LoadMode::Turbo);
    let both = [blocked_url_patterns(), turbo_blocked_url_patterns()].concat();
    assert_eq!(log.lock().unwrap().last_blocked(), both);
    engine.set_tracker_blocking(false).await.unwrap();
    assert_eq!(
        log.lock().unwrap().last_blocked(),
        turbo_blocked_url_patterns()
    );

    // No load event and never "complete": DOMContentLoaded has to be enough.
    let lists = log.lock().unwrap().lists();
    let info = quickly(engine.navigate(&tab.id, "http://site/dcl"))
        .await
        .unwrap();
    assert_eq!(
        log.lock().unwrap().lists(),
        lists,
        "target lookup not skipped"
    );
    assert_eq!(info.id, tab.id);
    assert_eq!(info.url, "http://site/dcl");
    assert_eq!(info.title, "");
    assert!(info.is_agent_tab);

    let checks = log.lock().unwrap().ready_checks();
    quickly(engine.navigate(&tab.id, "http://site/stale"))
        .await
        .unwrap();
    assert_eq!(
        log.lock().unwrap().ready_checks(),
        checks + 2,
        "returned on the previous document's event"
    );

    engine.set_load_mode(LoadMode::Standard).await.unwrap();
    assert!(log.lock().unwrap().last_blocked().is_empty());
    let loaded = quickly(engine.navigate(&tab.id, "http://site/full"))
        .await
        .unwrap();
    assert_eq!(loaded.title, "From list");
}

#[tokio::test]
async fn media_boost_is_opt_in_and_toggles() {
    let (port, log) = fake_chrome().await;
    let engine = CdpEngine::connect(port).await.unwrap();
    assert!(!engine.media_boost().await.unwrap());
    quickly(engine.new_tab(None, true)).await.unwrap();
    assert_eq!(log.lock().unwrap().last_blocked(), blocked_url_patterns());

    let stats = engine.set_media_boost(true).await.unwrap();
    assert!(stats.enabled);
    assert!(engine.media_boost().await.unwrap());
    assert_eq!(
        log.lock().unwrap().last_blocked(),
        [blocked_url_patterns(), media_boost_url_patterns()].concat()
    );

    engine.set_load_mode(LoadMode::Turbo).await.unwrap();
    assert_eq!(
        log.lock().unwrap().last_blocked(),
        [
            blocked_url_patterns(),
            turbo_blocked_url_patterns(),
            media_boost_url_patterns()
        ]
        .concat()
    );
    engine.set_tracker_blocking(false).await.unwrap();
    assert_eq!(
        log.lock().unwrap().last_blocked(),
        [turbo_blocked_url_patterns(), media_boost_url_patterns()].concat()
    );

    let stats = engine.set_media_boost(false).await.unwrap();
    assert!(!stats.enabled);
    assert!(!engine.media_boost().await.unwrap());
    assert_eq!(
        log.lock().unwrap().last_blocked(),
        turbo_blocked_url_patterns()
    );
}

#[tokio::test]
async fn media_boost_navigation_returns_at_dom_content_loaded() {
    let (port, log) = fake_chrome().await;
    let engine = CdpEngine::connect(port).await.unwrap();
    let tab = quickly(engine.new_tab(None, true)).await.unwrap();
    engine.set_media_boost(true).await.unwrap();
    assert_eq!(engine.load_mode().await.unwrap(), LoadMode::Standard);

    // No load event and never "complete": DOMContentLoaded has to be enough.
    let lists = log.lock().unwrap().lists();
    let checks = log.lock().unwrap().ready_checks();
    let info = quickly(engine.navigate(&tab.id, "http://site/dcl"))
        .await
        .unwrap();
    assert_eq!(
        log.lock().unwrap().lists(),
        lists,
        "target lookup not skipped"
    );
    assert_eq!(log.lock().unwrap().ready_checks(), checks + 1);
    assert_eq!(info.url, "http://site/dcl");
    assert_eq!(info.title, "");
    assert!(info.is_agent_tab);

    // Switched off, navigation waits for the full load again.
    engine.set_media_boost(false).await.unwrap();
    let pending = engine.navigate(&tab.id, "http://site/dcl");
    assert!(
        tokio::time::timeout(Duration::from_millis(500), pending)
            .await
            .is_err(),
        "default navigation returned before the load event"
    );
    let loaded = quickly(engine.navigate(&tab.id, "http://site/full"))
        .await
        .unwrap();
    assert_eq!(loaded.title, "From list");
}

const ADD: &str = "Page.addScriptToEvaluateOnNewDocument";
const REMOVE: &str = "Page.removeScriptToEvaluateOnNewDocument";

#[tokio::test]
async fn media_boost_off_never_registers_a_script() {
    let (port, log) = fake_chrome().await;
    let engine = CdpEngine::connect(port).await.unwrap();
    let tab = quickly(engine.new_tab(None, true)).await.unwrap();
    engine.set_load_mode(LoadMode::Turbo).await.unwrap();
    engine.set_tracker_blocking(false).await.unwrap();
    engine.set_media_boost(false).await.unwrap();
    quickly(engine.navigate(&tab.id, "http://site/full"))
        .await
        .unwrap();
    let log = log.lock().unwrap();
    assert!(log.calls(ADD).is_empty());
    assert!(log.calls(REMOVE).is_empty());
}

#[tokio::test]
async fn media_boost_registers_and_removes_the_youtube_script() {
    let (port, log) = fake_chrome().await;
    let engine = CdpEngine::connect(port).await.unwrap();
    quickly(engine.new_tab(None, true)).await.unwrap();

    engine.set_media_boost(true).await.unwrap();
    // Re-applying settings must not register a second copy.
    engine.set_media_boost(true).await.unwrap();
    engine.set_load_mode(LoadMode::Turbo).await.unwrap();
    let added = log.lock().unwrap().calls(ADD);
    assert_eq!(added.len(), 1);
    let source = added[0]["source"].as_str().unwrap();
    assert!(source.contains("febeco-media-boost-style"));
    assert!(source.contains("endsWith('.youtube.com')"));
    assert!(log.lock().unwrap().calls(REMOVE).is_empty());

    engine.set_media_boost(false).await.unwrap();
    engine.set_media_boost(false).await.unwrap();
    assert_eq!(
        log.lock().unwrap().calls(REMOVE),
        [json!({ "identifier": "script-1" })]
    );

    engine.set_media_boost(true).await.unwrap();
    engine.set_media_boost(false).await.unwrap();
    let log = log.lock().unwrap();
    assert_eq!(log.calls(ADD).len(), 2);
    assert_eq!(log.calls(REMOVE)[1], json!({ "identifier": "script-2" }));
}

#[tokio::test]
async fn media_boost_script_is_registered_before_the_first_load() {
    let (port, log) = fake_chrome().await;
    let engine = CdpEngine::connect(port).await.unwrap();
    engine.set_media_boost(true).await.unwrap();
    quickly(engine.new_tab(Some("http://site/full"), true))
        .await
        .unwrap();
    let log = log.lock().unwrap();
    let position = |method: &str| log.cdp.iter().position(|(m, _)| m == method).unwrap();
    assert!(position(ADD) < position("Page.navigate"));
}

#[tokio::test]
async fn media_boost_leaves_user_tabs_alone() {
    let (port, log) = fake_chrome_expecting(2).await;
    let engine = CdpEngine::connect(port).await.unwrap();
    engine.set_media_boost(true).await.unwrap();
    // "T1" was not created by the engine, so it is attached as a user tab.
    quickly(engine.run_script("T1", "1")).await.unwrap();
    assert!(log.lock().unwrap().calls(ADD).is_empty());
}
