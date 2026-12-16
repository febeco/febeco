//! Browser process lifecycle and DevTools readiness polling.

use std::net::{Ipv4Addr, TcpListener};
use std::process::Stdio;
use std::time::{Duration, Instant};

use febeco_contracts::{FebecoError, FebecoResult, LaunchConfig, LaunchInfo};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};

use crate::{
    build_lightweight_args, ensure_isolated_profile, find_chrome_binary, inherit_session,
    is_chrome_for_testing,
};

/// Generous on purpose: the first start after an install can take tens of
/// seconds while antivirus scans the freshly written runtime.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(90);
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_RESPONSE: usize = 64 * 1024;

/// A browser started by [`launch`]. Dropping it kills the process.
#[derive(Debug)]
pub struct RunningBrowser {
    pub info: LaunchInfo,
    child: Option<Child>,
}

impl RunningBrowser {
    /// Kills the browser and waits for it to exit. Safe to call repeatedly.
    ///
    /// This is a hard kill; send CDP `Browser.close` first if recent cookie or
    /// storage writes must be flushed to disk.
    pub async fn shutdown(&mut self) -> FebecoResult<()> {
        if let Some(child) = self.child.as_mut() {
            if child.try_wait()?.is_none() {
                child.kill().await?;
            }
            self.child = None;
        }
        Ok(())
    }

    /// Waits until the browser process exits on its own.
    pub async fn wait(&mut self) -> FebecoResult<()> {
        if let Some(child) = self.child.as_mut() {
            let _ = child.wait().await?;
            self.child = None;
        }
        Ok(())
    }
}

/// Starts a browser and waits until its DevTools endpoint answers.
pub async fn launch(config: LaunchConfig) -> FebecoResult<RunningBrowser> {
    launch_with_timeout(config, STARTUP_TIMEOUT).await
}

async fn launch_with_timeout(
    mut config: LaunchConfig,
    timeout: Duration,
) -> FebecoResult<RunningBrowser> {
    if config.port == 0 {
        return Err(FebecoError::LaunchFailed("port must be non-zero".into()));
    }
    let chrome_path = find_chrome_binary(config.chrome_path.as_deref())?;
    // Otherwise we would attach to whatever browser already owns the port.
    TcpListener::bind((Ipv4Addr::LOCALHOST, config.port)).map_err(|e| {
        FebecoError::LaunchFailed(format!("port {} is unavailable: {e}", config.port))
    })?;

    config.profile_dir = std::path::absolute(&config.profile_dir)?;
    // Never share a user-data dir with the user's Chrome or BrowserOS neo.
    ensure_isolated_profile(&config.profile_dir)?;
    tokio::fs::create_dir_all(&config.profile_dir).await?;
    if let Some(source) = config.inherit_profile.clone() {
        let target = config.profile_dir.clone();
        let copied = tokio::task::spawn_blocking(move || inherit_session(&source, &target))
            .await
            .map_err(|e| FebecoError::Internal(format!("session copy task failed: {e}")))??;
        tracing::debug!(copied, "inherited session files");
    }

    // Window titles and menus say "Febeco Browser", not "Chromium".
    match crate::brand_runtime(&chrome_path) {
        Ok(0) => {}
        Ok(n) => tracing::info!(strings = n, "rebranded runtime locale strings"),
        Err(e) => tracing::debug!(error = %e, "runtime branding skipped"),
    }

    let started = Instant::now();
    let mut cmd = Command::new(&chrome_path);
    cmd.args(build_lightweight_args(&config));
    if is_chrome_for_testing(&chrome_path) {
        // The only switch Chromium honours to skip the Chrome for Testing infobar.
        cmd.arg("--test-type=gpu");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // Detach from any parent CREATE_NO_WINDOW flag so the browser window
        // always opens visibly on the user's desktop.
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| FebecoError::LaunchFailed(format!("{}: {e}", chrome_path.display())))?;
    let pid = child.id().unwrap_or_default();

    let version = loop {
        if let Some(status) = child.try_wait()? {
            return Err(FebecoError::LaunchFailed(format!(
                "browser exited during startup ({status}); \
                 is another instance already using {}?",
                config.profile_dir.display()
            )));
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            child.kill().await?;
            return Err(FebecoError::Timeout(format!(
                "no DevTools endpoint on port {} after {timeout:?}",
                config.port
            )));
        }
        let attempt = fetch_version(config.port);
        if let Ok(Ok(version)) = tokio::time::timeout(remaining.min(REQUEST_TIMEOUT), attempt).await
        {
            break version;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    };

    Ok(RunningBrowser {
        info: LaunchInfo {
            pid,
            port: config.port,
            ws_debugger_url: version.ws_debugger_url,
            browser_version: version.browser,
            chrome_path,
            profile_dir: config.profile_dir,
            startup_ms: started.elapsed().as_millis() as u64,
        },
        child: Some(child),
    })
}

#[derive(Debug, PartialEq)]
struct Version {
    browser: String,
    ws_debugger_url: String,
}

async fn fetch_version(port: u16) -> FebecoResult<Version> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
    let request = format!(
        "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await?;

    // DevTools may keep the socket open, so stop as soon as the body parses.
    let mut response = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = stream.read(&mut chunk).await?;
        response.extend_from_slice(&chunk[..read]);
        match parse_version(&response) {
            Ok(version) => return Ok(version),
            Err(e) if read == 0 || response.len() > MAX_RESPONSE => return Err(e),
            Err(_) => {}
        }
    }
}

fn parse_version(response: &[u8]) -> FebecoResult<Version> {
    let invalid = |why: &str| FebecoError::Protocol(format!("/json/version: {why}"));
    let text = std::str::from_utf8(response).map_err(|_| invalid("not UTF-8"))?;
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| invalid("incomplete headers"))?;
    if head.split_whitespace().nth(1) != Some("200") {
        return Err(invalid("status is not 200"));
    }
    let json: serde_json::Value =
        serde_json::from_str(body.trim()).map_err(|_| invalid("invalid JSON"))?;
    let field = |name: &str| {
        json.get(name)
            .and_then(|v| v.as_str())
            .map(str::to_owned)
            .ok_or_else(|| invalid(name))
    };
    Ok(Version {
        browser: field("Browser")?,
        ws_debugger_url: field("webSocketDebuggerUrl")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use tokio::net::TcpListener as AsyncListener;

    const BODY: &str =
        r#"{"Browser":"Chrome/1.2","webSocketDebuggerUrl":"ws://127.0.0.1/devtools/browser/x"}"#;

    fn expected() -> Version {
        Version {
            browser: "Chrome/1.2".into(),
            ws_debugger_url: "ws://127.0.0.1/devtools/browser/x".into(),
        }
    }

    fn free_port() -> u16 {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    #[test]
    fn parses_only_complete_successful_responses() {
        let ok = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{BODY}");
        assert_eq!(parse_version(ok.as_bytes()).unwrap(), expected());
        for bad in [
            ok[..ok.len() - 5].to_string(),
            ok.replace("200 OK", "404 Not Found"),
            "HTTP/1.1 200 OK\r\n\r\n{}".to_string(),
            "HTTP/1.1 200 OK\r\n".to_string(),
        ] {
            assert!(parse_version(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn fetches_split_response_from_a_server_that_keeps_the_socket_open() {
        let listener = AsyncListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let read = socket.read(&mut request).await.unwrap();
            assert!(request[..read].starts_with(b"GET /json/version HTTP/1.1\r\n"));
            socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
            socket.write_all(BODY.as_bytes()).await.unwrap();
            socket // keep it open until the client is done
        });
        let version = tokio::time::timeout(Duration::from_secs(5), fetch_version(port))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(version, expected());
        drop(server.await.unwrap());
    }

    fn config(tmp: &TempDir, chrome: std::path::PathBuf, port: u16) -> LaunchConfig {
        LaunchConfig {
            chrome_path: Some(chrome),
            profile_dir: tmp.path().join("profile"),
            port,
            headless: true,
            ..LaunchConfig::default()
        }
    }

    #[tokio::test]
    async fn rejects_missing_binary_zero_port_and_busy_port() {
        let tmp = TempDir::new();
        let exe = std::env::current_exe().unwrap();
        let missing = config(&tmp, tmp.path().join("nope"), free_port());
        assert!(matches!(
            launch(missing).await,
            Err(FebecoError::ChromeNotFound(_))
        ));
        assert!(matches!(
            launch(config(&tmp, exe.clone(), 0)).await,
            Err(FebecoError::LaunchFailed(_))
        ));
        let busy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = busy.local_addr().unwrap().port();
        assert!(matches!(
            launch(config(&tmp, exe, port)).await,
            Err(FebecoError::LaunchFailed(m)) if m.contains("unavailable")
        ));
    }

    #[tokio::test]
    async fn early_exit_is_reported() {
        // The test harness itself rejects Chrome's flags and exits at once.
        let tmp = TempDir::new();
        let exe = std::env::current_exe().unwrap();
        let result = launch(config(&tmp, exe, free_port())).await;
        assert!(
            matches!(&result, Err(FebecoError::LaunchFailed(m)) if m.contains("exited")),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn gives_up_after_the_startup_timeout() {
        let tmp = TempDir::new();
        let exe = std::env::current_exe().unwrap();
        let result = launch_with_timeout(config(&tmp, exe, free_port()), Duration::ZERO).await;
        assert!(matches!(result, Err(FebecoError::Timeout(_))), "{result:?}");
    }

    #[tokio::test]
    #[ignore = "needs an installed Chromium-based browser"]
    async fn launches_and_shuts_down_a_real_browser() {
        let tmp = TempDir::new();
        let port = free_port();
        let mut real = config(&tmp, find_chrome_binary(None).unwrap(), port);
        real.chrome_path = None;
        let mut browser = launch(real).await.unwrap();
        println!("{:#?}", browser.info);
        assert_eq!(browser.info.port, port);
        assert!(browser.info.ws_debugger_url.starts_with("ws://"));
        browser.shutdown().await.unwrap();
        browser.shutdown().await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(fetch_version(port).await.is_err());
    }
}
