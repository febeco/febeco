//! End-to-end check against a real Chrome with a throwaway profile.
//!
//! `cargo test -p febeco-engine --test live_chrome -- --ignored`
//! Set `FEBECO_CHROME` to override the binary, `FEBECO_HEADFUL=1` to run a
//! (mostly off-screen) window instead of headless, and `FEBECO_IDLE_SECS=40`
//! to leave the background tab idle before input and screenshots.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use febeco_contracts::{
    ActionRequest, BrowserBackend, CollabMode, CollabState, FebecoError, LoadMode, PdfOptions,
    ScreenshotFormat, ScreenshotOptions, SnapshotNode,
};
use febeco_engine::CdpEngine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PAGE: &str = r#"<!doctype html><title>Fixture</title>
<script src="https://www.google-analytics.com/analytics.js"></script>
<h1>Fixture heading</h1>
<p>Some <strong>bold</strong> text and a <a href="/next">next page</a>.</p>
<label>Name <input id="name" value="old"></label>
<label>Color <select id="color"><option value="r">Red</option><option value="g">Green</option></select></label>
<button onclick="out.textContent = 'hello ' + document.getElementById('name').value + ' ' + color.value">Greet</button>
<button onclick="alert('blocking?'); out.textContent = 'after alert'">Alert</button>
<div id="out"></div>
<div style="height:3000px"></div>"#;

/// `/hang` never answers, so this page is parsed but never finishes loading.
const HEAVY: &str = r#"<!doctype html><title>Heavy</title>
<img src="/pic.png?v=1"><img src="/hang"><h1>Parsed</h1>"#;

struct Chrome {
    child: Child,
    profile: PathBuf,
}

impl Drop for Chrome {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        std::thread::sleep(Duration::from_millis(500));
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

async fn launch() -> (Chrome, u16) {
    let binary = std::env::var("FEBECO_CHROME")
        .unwrap_or_else(|_| r"C:\Program Files\Google\Chrome\Application\chrome.exe".into());
    let profile = std::env::temp_dir().join(format!(
        "febeco-engine-e2e-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let mut command = Command::new(binary);
    command
        .arg("--remote-debugging-port=0")
        .arg(format!("--user-data-dir={}", profile.display()))
        .args(["--no-first-run", "--no-default-browser-check"]);
    if std::env::var_os("FEBECO_HEADFUL").is_some() {
        command.args(["--window-position=-2400,-2400", "--window-size=900,700"]);
    } else {
        command.arg("--headless=new");
    }
    let child = command
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start chrome");
    let chrome = Chrome { child, profile };
    let port_file = chrome.profile.join("DevToolsActivePort");
    for _ in 0..200 {
        let port = std::fs::read_to_string(&port_file)
            .ok()
            .and_then(|s| s.lines().next()?.parse().ok());
        if let Some(port) = port {
            return (chrome, port);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("chrome did not open a debugging port");
}

async fn serve() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                if buf[..n].starts_with(b"GET /hang") {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
                let body = if buf[..n].starts_with(b"GET /heavy") {
                    HEAVY
                } else if buf[..n].starts_with(b"GET /next") {
                    "<title>Next</title><button>Arrived</button>"
                } else {
                    PAGE
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    url
}

/// Chrome throttles background tabs after a while; this reproduces that.
async fn idle() {
    let secs = std::env::var("FEBECO_IDLE_SECS")
        .ok()
        .and_then(|s| s.parse().ok());
    tokio::time::sleep(Duration::from_secs(secs.unwrap_or(0))).await;
}

fn find(nodes: &[SnapshotNode], role: &str, name: &str) -> String {
    nodes
        .iter()
        .find(|n| n.role == role && n.name.starts_with(name))
        .unwrap_or_else(|| panic!("no {role} {name:?} in {nodes:#?}"))
        .ref_id
        .clone()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a local Chrome"]
async fn drives_a_real_browser() {
    let (_chrome, port) = launch().await;
    let url = serve().await;
    let engine = CdpEngine::connect(port).await.unwrap();

    let user_tabs = engine.list_tabs().await.unwrap();
    assert!(user_tabs.iter().all(|t| !t.is_agent_tab));

    let tab = engine.new_tab(Some(&url), true).await.unwrap();
    assert!(tab.is_agent_tab);
    assert_eq!(tab.title, "Fixture");
    let id = tab.id.as_str();

    let stats = engine.block_stats().await.unwrap();
    assert!(stats.enabled);
    assert_eq!(stats.blocked_requests, 1, "analytics.js should be blocked");

    let snap = engine.snapshot(id).await.unwrap();
    assert_eq!(snap.nodes[0].ref_id, "e1");
    let input = find(&snap.nodes, "textbox", "Name");
    let select = find(&snap.nodes, "combobox", "Color");
    let greet = find(&snap.nodes, "button", "Greet");

    idle().await;
    let result = engine
        .act(
            id,
            ActionRequest::Batch {
                actions: vec![
                    ActionRequest::Type {
                        ref_id: input.clone(),
                        text: "world".into(),
                        clear_first: true,
                    },
                    ActionRequest::Select {
                        ref_id: select,
                        value: "Green".into(),
                    },
                    ActionRequest::Click { ref_id: greet },
                ],
            },
        )
        .await
        .unwrap();
    assert!(result.ok, "{result:?}");
    assert!(result.diff.added_nodes > 0, "{result:?}");
    assert!(result.diff.summary.contains("hello world g"), "{result:?}");

    // Refs survive an action; Enter on the focused button clicks it again.
    let typed = ActionRequest::Type {
        ref_id: input,
        text: "!".into(),
        clear_first: false,
    };
    assert!(engine.act(id, typed).await.unwrap().ok);
    let lines = engine.grep_page(id, "HELLO").await.unwrap();
    assert_eq!(lines, ["hello world g"]);

    let alert = find(&snap.nodes, "button", "Alert");
    let result = engine
        .act(id, ActionRequest::Click { ref_id: alert })
        .await
        .unwrap();
    assert!(result.diff.summary.contains("after alert"), "{result:?}");

    idle().await;
    engine
        .act(id, ActionRequest::Scroll { delta_y: 500 })
        .await
        .unwrap();
    let scrolled = engine.run_script(id, "Math.round(scrollY)").await.unwrap();
    assert_eq!(scrolled.value, 500);
    engine
        .act(id, ActionRequest::Press { key: "Tab".into() })
        .await
        .unwrap();

    let markdown = engine.read_markdown(id).await.unwrap();
    assert!(markdown.contains("# Fixture heading"), "{markdown}");
    assert!(markdown.contains("**bold**"), "{markdown}");
    assert!(markdown.contains("[next page]("), "{markdown}");

    let awaited = engine
        .run_script(id, "new Promise(r => setTimeout(() => r({a: 1}), 100))")
        .await
        .unwrap();
    assert_eq!(awaited.value["a"], 1);
    let thrown = engine
        .run_script(id, "throw new Error('boom')")
        .await
        .unwrap();
    assert!(!thrown.ok && thrown.error.unwrap().contains("boom"));

    idle().await;
    let png = engine.screenshot_png(id).await.unwrap();
    assert!(png.starts_with(b"\x89PNG"));

    let snap = engine.snapshot(id).await.unwrap();
    let link = find(&snap.nodes, "link", "next page");
    let result = engine
        .act(
            id,
            ActionRequest::Click {
                ref_id: link.clone(),
            },
        )
        .await
        .unwrap();
    assert!(result.diff.url_changed, "{result:?}");
    assert!(result.diff.new_url.ends_with("/next"));
    let stale = engine.act(id, ActionRequest::Click { ref_id: link }).await;
    assert!(
        matches!(stale, Err(FebecoError::RefNotFound(_))),
        "{stale:?}"
    );

    // Turning blocking off lets the request through (it is not counted).
    let before = engine.block_stats().await.unwrap().blocked_requests;
    assert!(!engine.set_tracker_blocking(false).await.unwrap().enabled);
    engine.navigate(id, &url).await.unwrap();
    assert_eq!(engine.block_stats().await.unwrap().blocked_requests, before);
    assert!(engine.set_tracker_blocking(true).await.unwrap().enabled);
    engine.navigate(id, &url).await.unwrap();
    assert_eq!(
        engine.block_stats().await.unwrap().blocked_requests,
        before + 1
    );

    // Turbo drops the image and returns while the page is still loading, also
    // when the document being left has not finished loading either.
    engine.set_load_mode(LoadMode::Turbo).await.unwrap();
    let before = engine.block_stats().await.unwrap().blocked_requests;
    for path in ["heavy?1", "heavy?2"] {
        let heavy = format!("{url}{path}");
        let started = std::time::Instant::now();
        let info = engine.navigate(id, &heavy).await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(5), "{info:?}");
        assert_eq!(info.url, heavy);
        let state = engine
            .run_script(id, "[location.href, document.readyState]")
            .await
            .unwrap();
        assert_eq!(state.value, serde_json::json!([heavy, "interactive"]));
    }
    assert!(engine.block_stats().await.unwrap().blocked_requests >= before + 2);
    engine.set_load_mode(LoadMode::Standard).await.unwrap();
    assert_eq!(engine.navigate(id, &url).await.unwrap().title, "Fixture");

    // A user-visible tab is not flagged, and closing works for both kinds.
    let user = engine.new_tab(None, false).await.unwrap();
    assert!(!user.is_agent_tab);
    let tabs = engine.list_tabs().await.unwrap();
    assert_eq!(tabs.iter().filter(|t| t.is_agent_tab).count(), 1);
    engine.close_tab(id).await.unwrap();
    engine.close_tab(&user.id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let gone = engine.snapshot(id).await;
    assert!(matches!(gone, Err(FebecoError::TabNotFound(_))), "{gone:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a local Chrome"]
async fn screenshot_pdf_collab_and_discard() {
    let (_chrome, port) = launch().await;
    let url = serve().await;
    let engine = CdpEngine::connect(port).await.unwrap();
    let tab = engine.new_tab(Some(&url), true).await.unwrap();
    let id = tab.id.as_str();

    let full = engine
        .screenshot_with_options(id, ScreenshotOptions::default())
        .await
        .unwrap();
    assert!(full.width > 320 && full.height > 0, "{}", full.width);
    for format in [
        ScreenshotFormat::Png,
        ScreenshotFormat::Jpeg,
        ScreenshotFormat::Webp,
    ] {
        let opts = ScreenshotOptions {
            format,
            max_width: Some(320),
            skip_if_unchanged: true,
            ..ScreenshotOptions::default()
        };
        let first = engine.screenshot_with_options(id, opts).await.unwrap();
        assert!(!first.unchanged && !first.bytes.is_empty());
        assert_eq!(first.width, 320, "{format:?}");
        let again = engine.screenshot_with_options(id, opts).await.unwrap();
        assert!(again.unchanged && again.bytes.is_empty(), "{format:?}");
    }

    let pdf = engine.print_pdf(id, PdfOptions::default()).await.unwrap();
    assert!(pdf.starts_with(b"%PDF-"));

    let state = CollabState {
        mode: CollabMode::Working,
        label: "busy".into(),
        ..CollabState::default()
    };
    engine.set_collab_state(id, state).await.unwrap();
    let seen = engine
        .run_script(id, "window.__FEBECO_COLLAB_STATUS__.mode")
        .await
        .unwrap();
    assert_eq!(seen.value, "working");

    // Put another tab in front of the agent tab, then freeze it.
    engine.new_tab(None, false).await.unwrap();
    engine
        .run_script(id, "window.ticks = 0; void setInterval(() => ticks++, 100)")
        .await
        .unwrap();
    let report = engine.discard_inactive_tabs(&[]).await.unwrap();
    assert_eq!(report.discarded_tabs, [id], "{report:?}");
    // Settings still reach a frozen tab.
    engine.set_load_mode(LoadMode::Turbo).await.unwrap();
    engine.set_load_mode(LoadMode::Standard).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;

    // Using the tab thaws it: timers did not run meanwhile, and do again now.
    let before = engine.run_script(id, "ticks").await.unwrap();
    assert!(before.value.as_u64().unwrap() < 10, "{before:?}");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let after = engine.run_script(id, "ticks").await.unwrap();
    assert!(after.value.as_u64() > before.value.as_u64(), "{after:?}");
    let shot = engine
        .screenshot_with_options(id, ScreenshotOptions::default())
        .await
        .unwrap();
    assert!(!shot.bytes.is_empty());
}
