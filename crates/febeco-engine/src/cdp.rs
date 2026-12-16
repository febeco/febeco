//! One CDP WebSocket connection per page target.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use febeco_contracts::{FebecoError, FebecoResult};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;

pub(crate) const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Ids for messages sent by the reader task itself; replies to them are ignored.
/// CDP ids must fit in an i32.
const INTERNAL_ID: u64 = 1 << 30;

/// `None` once the connection is closed, so no caller can queue after the fact.
type Pending = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Value>>>>>;

pub(crate) struct CdpConnection {
    out: mpsc::UnboundedSender<String>,
    pending: Pending,
    events: broadcast::Sender<String>,
    next_id: AtomicU64,
    /// Identifier of the media boost script registered in this session, if any.
    /// Lives here because Chrome drops the registration along with the session.
    pub boost_script: tokio::sync::Mutex<Option<String>>,
    /// Identifier of the per-tab expert script (badge label, social guard).
    pub expert_script: tokio::sync::Mutex<Option<(String, String)>>,
}

impl CdpConnection {
    /// `blocked` counts requests rejected by `Network.setBlockedURLs`.
    /// `dismiss_dialogs` keeps JS dialogs from stalling unattended tabs.
    pub async fn open(
        ws_url: &str,
        blocked: Arc<AtomicU64>,
        dismiss_dialogs: bool,
    ) -> FebecoResult<Self> {
        let config = WebSocketConfig::default()
            .max_message_size(None)
            .max_frame_size(None);
        let (ws, _) = tokio::time::timeout(
            CALL_TIMEOUT,
            tokio_tungstenite::connect_async_with_config(ws_url, Some(config), false),
        )
        .await
        .map_err(|_| FebecoError::Timeout("websocket connect".into()))?
        .map_err(|e| FebecoError::Cdp(format!("websocket connect: {e}")))?;

        let (mut sink, mut stream) = ws.split();
        let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
        let (events, _) = broadcast::channel(256);
        let pending: Pending = Arc::new(Mutex::new(Some(HashMap::new())));

        let task_pending = pending.clone();
        let task_events = events.clone();
        tokio::spawn(async move {
            let mut internal_id = INTERNAL_ID;
            loop {
                tokio::select! {
                    outgoing = out_rx.recv() => {
                        let Some(text) = outgoing else { break };
                        if sink.send(Message::text(text)).await.is_err() {
                            break;
                        }
                    }
                    incoming = stream.next() => {
                        let text = match incoming {
                            Some(Ok(Message::Text(t))) => t,
                            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                            Some(Ok(_)) => continue,
                        };
                        let Ok(msg) = serde_json::from_str::<Value>(&text) else { continue };
                        if let Some(id) = msg["id"].as_u64() {
                            let waiter = task_pending
                                .lock()
                                .unwrap()
                                .as_mut()
                                .and_then(|p| p.remove(&id));
                            if let Some(waiter) = waiter {
                                let _ = waiter.send(msg);
                            }
                            continue;
                        }
                        let Some(method) = msg["method"].as_str() else { continue };
                        // The session is dead once the target is gone or crashed.
                        if method == "Inspector.detached" || method == "Inspector.targetCrashed" {
                            break;
                        }
                        if method == "Network.loadingFailed"
                            && msg["params"]["blockedReason"] == "inspector"
                        {
                            blocked.fetch_add(1, Ordering::Relaxed);
                        }
                        if method == "Page.javascriptDialogOpening" && dismiss_dialogs {
                            internal_id += 1;
                            let reply = json!({
                                "id": internal_id,
                                "method": "Page.handleJavaScriptDialog",
                                "params": { "accept": false },
                            });
                            if sink.send(Message::text(reply.to_string())).await.is_err() {
                                break;
                            }
                        }
                        // Only page lifecycle events are awaited; forwarding the
                        // network chatter would push them out of the buffer.
                        if method.starts_with("Page.") {
                            let _ = task_events.send(method.to_string());
                        }
                    }
                }
            }
            task_pending.lock().unwrap().take();
            let _ = sink.close().await;
        });

        Ok(Self {
            out,
            pending,
            events,
            next_id: AtomicU64::new(1),
            boost_script: Default::default(),
            expert_script: Default::default(),
        })
    }

    pub fn is_closed(&self) -> bool {
        self.pending.lock().unwrap().is_none()
    }

    /// Stream of `Page.*` event method names.
    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.events.subscribe()
    }

    pub async fn call(&self, method: &str, params: Value) -> FebecoResult<Value> {
        self.call_with_timeout(method, params, CALL_TIMEOUT).await
    }

    pub async fn call_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> FebecoResult<Value> {
        let closed = || FebecoError::Cdp(format!("{method}: connection closed"));
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        match self.pending.lock().unwrap().as_mut() {
            Some(p) => p.insert(id, tx),
            None => return Err(closed()),
        };
        let request = json!({ "id": id, "method": method, "params": params });
        self.out.send(request.to_string()).map_err(|_| closed())?;
        let mut reply = match tokio::time::timeout(timeout, rx).await {
            Ok(reply) => reply.map_err(|_| closed())?,
            Err(_) => {
                if let Some(p) = self.pending.lock().unwrap().as_mut() {
                    p.remove(&id);
                }
                return Err(FebecoError::Timeout(method.to_string()));
            }
        };
        if let Some(err) = reply.get("error") {
            let message = err["message"].as_str().unwrap_or("unknown error");
            return Err(FebecoError::Cdp(format!("{method}: {message}")));
        }
        Ok(reply["result"].take())
    }
}
