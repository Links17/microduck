use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::Value;
use studio_core::{Error, Result};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot, watch};
use tracing::{debug, trace, warn};

use crate::transport::{ControlTransport, SessionInfo};

#[derive(Clone, Debug)]
pub struct Notification {
    pub method: String,
    pub params: Value,
}

struct Pending {
    tx: oneshot::Sender<Result<Value>>,
}

enum Command {
    Send(String),
    Close,
}

/// JSON-RPC over one `ControlTransport`.
///
/// `mediad` and `btd` deliberately do not correlate replies
/// (`remote-webrtc.md` §5), but JSON-RPC responses still carry the id the
/// request was sent with. This type is the only place that table exists.
pub struct RpcClient {
    tx: mpsc::Sender<Command>,
    pending: Arc<Mutex<HashMap<u64, Pending>>>,
    next_id: AtomicU64,
    last: Arc<Mutex<HashMap<String, Value>>>,
    state_tx: watch::Sender<Option<Value>>,
    events_tx: broadcast::Sender<Notification>,
}

impl RpcClient {
    pub async fn start(mut transport: Box<dyn ControlTransport>) -> Result<(Self, SessionInfo)> {
        let (tx, rx) = mpsc::channel(64);
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let last = Arc::new(Mutex::new(HashMap::new()));
        let (state_tx, _) = watch::channel(None);
        let (events_tx, _) = broadcast::channel(128);
        let (session_tx, session_rx) = oneshot::channel();

        let pump_pending = pending.clone();
        let pump_last = last.clone();
        let pump_state = state_tx.clone();
        let pump_events = events_tx.clone();

        tokio::spawn(async move {
            match transport.open().await {
                Ok(session) => {
                    let _ = session_tx.send(Ok(session));
                }
                Err(error) => {
                    let _ = session_tx.send(Err(error));
                    return;
                }
            }
            pump(
                transport,
                rx,
                pump_pending,
                pump_last,
                pump_state,
                pump_events,
            )
            .await;
        });

        let session = session_rx.await.map_err(|_| Error::Closed)??;
        debug!(?session, "rpc session opened");
        Ok((
            Self {
                tx,
                pending,
                next_id: AtomicU64::new(1),
                last,
                state_tx,
                events_tx,
            },
            session,
        ))
    }

    pub async fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        debug!(id, method, "rpc request");
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, Pending { tx });

        let line = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        })
        .to_string();

        if self.tx.send(Command::Send(line)).await.is_err() {
            self.pending.lock().await.remove(&id);
            warn!(id, method, "rpc command channel closed");
            return Err(Error::Closed);
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(Error::Closed),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                warn!(id, method, "rpc request timed out");
                Err(Error::Timeout(method.to_owned()))
            }
        }
    }

    pub async fn close(&self) {
        debug!("rpc close requested");
        let _ = self.tx.send(Command::Close).await;
    }

    pub fn state(&self) -> watch::Receiver<Option<Value>> {
        self.state_tx.subscribe()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Notification> {
        self.events_tx.subscribe()
    }

    pub async fn last_notification(&self, method: &str) -> Option<Value> {
        self.last.lock().await.get(method).cloned()
    }
}

async fn pump(
    mut transport: Box<dyn ControlTransport>,
    mut commands: mpsc::Receiver<Command>,
    pending: Arc<Mutex<HashMap<u64, Pending>>>,
    last: Arc<Mutex<HashMap<String, Value>>>,
    state: watch::Sender<Option<Value>>,
    events: broadcast::Sender<Notification>,
) {
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Send(line)) => {
                    if let Err(error) = transport.send(&line).await {
                        warn!(error = %error.coded(), "transport send failed");
                        fail_pending(&pending, error).await;
                        break;
                    }
                }
                Some(Command::Close) | None => break,
            },
            line = transport.recv() => match line {
                Ok(Some(line)) => dispatch(&line, &pending, &last, &state, &events).await,
                Ok(None) => {
                    debug!("transport closed by peer");
                    fail_pending(&pending, Error::Closed).await;
                    break;
                }
                Err(error) => {
                    warn!(error = %error.coded(), "transport read failed");
                    fail_pending(&pending, error).await;
                    break;
                }
            },
        }
    }
    debug!("rpc pump stopped");
    let _ = transport.close().await;
    fail_pending(&pending, Error::Closed).await;
}

async fn dispatch(
    line: &str,
    pending: &Arc<Mutex<HashMap<u64, Pending>>>,
    last: &Arc<Mutex<HashMap<String, Value>>>,
    state: &watch::Sender<Option<Value>>,
    events: &broadcast::Sender<Notification>,
) {
    let value: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(error) => {
            debug!(error = %error, "dropping malformed json-rpc line");
            return;
        }
    };

    if let Some(id) = value.get("id").and_then(Value::as_u64) {
        let waiting = pending.lock().await.remove(&id);
        if let Some(Pending { tx }) = waiting {
            let result = match value.get("error") {
                Some(error) => {
                    let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32603);
                    let message = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("rpc error")
                        .to_owned();
                    debug!(id, code, "rpc error response");
                    Err(Error::Rpc { code, message })
                }
                None => Ok(value.get("result").cloned().unwrap_or(Value::Null)),
            };
            let _ = tx.send(result);
        } else {
            debug!(id, "dropping reply with no pending request");
        }
        return;
    }

    if let Some(method) = value.get("method").and_then(Value::as_str) {
        trace!(method, "notification");
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        last.lock().await.insert(method.to_owned(), params.clone());
        if method == "robot.state" {
            let _ = state.send(Some(params.clone()));
        }
        let _ = events.send(Notification {
            method: method.to_owned(),
            params,
        });
    }
}

async fn fail_pending(pending: &Arc<Mutex<HashMap<u64, Pending>>>, error: Error) {
    let reason = error.to_string();
    let mut pending = pending.lock().await;
    if !pending.is_empty() {
        debug!(count = pending.len(), "failing pending rpc calls");
    }
    for (_, Pending { tx }) in pending.drain() {
        let _ = tx.send(Err(Error::Message(reason.clone())));
    }
}
