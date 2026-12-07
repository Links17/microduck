//! The shell's one robot session.
//!
//! The UI never holds a transport or a JSON envelope: it asks this type for a
//! typed operation, and this type asks `studio-robot`. The Tauri command layer
//! is a thin wrapper; the tests drive these methods directly against a fake
//! transport.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use duck_ipc_proto::{LoadPolicyParams, PolicyFetchParams, SkillParams};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use studio_core::{Error, ErrorCode, Result};
use studio_robot::transport::{ControlTransport, UnixTransport, WebRtcTransport};
use studio_robot::{Notification, RobotClient};
use tokio::sync::{Mutex, broadcast, watch};
use tracing::{debug, info};

/// Where the shell should connect.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConnectRequest {
    /// The robot's LAN address. `port` is the signalling port; absent means 8443.
    Lan {
        host: String,
        #[serde(default)]
        port: Option<u16>,
    },
    /// A local `robotd`/`duck-body` socket, for development.
    Unix { socket: String },
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TransportKind {
    #[default]
    Lan,
    Unix,
}

/// What the UI shows once a transport is open. `generation` lets the event
/// forwarder stop when a newer session replaces this one.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionFacts {
    pub generation: u64,
    pub kind: TransportKind,
    pub endpoint: String,
    pub peer_id: Option<String>,
    pub api_version: Option<u32>,
    pub rotate: Option<u16>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SlotSummary {
    pub slot: String,
    pub path: Option<String>,
    pub origin: Option<String>,
    pub overridden: bool,
    pub error: Option<String>,
}

impl From<duck_ipc_proto::PolicySlot> for SlotSummary {
    fn from(slot: duck_ipc_proto::PolicySlot) -> Self {
        Self {
            slot: slot.slot,
            path: slot.path,
            origin: slot.origin,
            overridden: slot.overridden,
            error: slot.error,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PolicySummary {
    pub mode: String,
    pub enabled: bool,
    pub slots: Vec<SlotSummary>,
    pub skills: Vec<String>,
    pub change_error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SkillSummary {
    pub name: String,
    pub duration: Option<f64>,
    pub overridden: bool,
    pub built_in: bool,
}

/// A configured skill to add or replace. Omitted fields mean the robot's
/// defaults, which is what `robot.setSkill` documents: a name with only a
/// duration overrides a built-in's timing without naming its file.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SkillEdit {
    pub name: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub command: Option<[f64; 3]>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum IntentRequest {
    Stop,
    Relax,
    Init,
    Run { skill: String },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IntentOutcome {
    pub accepted: bool,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FetchRequest {
    pub repo: String,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FetchSummary {
    pub path: String,
    pub repo: String,
    pub revision: String,
    pub commit: Option<String>,
    pub file: String,
    pub origin: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub kind: Option<String>,
    pub duration_s: Option<f64>,
    pub schema_version: Option<u32>,
}

/// Load one slot from a file the robot can see.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoadPolicyRequest {
    pub slot: String,
    #[serde(default)]
    pub path: Option<String>,
}

/// What the robot did, and what it says it is now running.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoadOutcome {
    pub accepted: bool,
    pub reason: Option<String>,
    /// The slot as `robot.policies` reports it after the load.
    pub slot: Option<SlotSummary>,
    /// True when the load was accepted but the slot does not name the requested
    /// file — the robot fell back, and saying "deployed" would be a lie.
    pub uncertain: bool,
}

struct SharedSession {
    client: Arc<RobotClient>,
    facts: SessionFacts,
}

/// The workbench's robot state. Cloneable so the Tauri commands and the event
/// forwarders share one session table.
#[derive(Clone)]
pub struct StudioState {
    session: Arc<Mutex<Option<SharedSession>>>,
    /// Serializes connect/disconnect so two clicks cannot leave an orphaned
    /// transport racing a newer one.
    transition: Arc<Mutex<()>>,
    generation: Arc<AtomicU64>,
}

impl Default for StudioState {
    fn default() -> Self {
        Self::new()
    }
}

impl StudioState {
    pub fn new() -> Self {
        Self {
            session: Arc::new(Mutex::new(None)),
            transition: Arc::new(Mutex::new(())),
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    pub async fn current(&self) -> Option<SessionFacts> {
        self.session
            .lock()
            .await
            .as_ref()
            .map(|session| session.facts.clone())
    }

    /// Open the transport the request names and replace any current session.
    pub async fn connect(&self, request: ConnectRequest) -> Result<SessionFacts> {
        let (transport, kind, endpoint) = transport_for(request)?;
        self.connect_transport(transport, kind, endpoint).await
    }

    pub async fn connect_transport(
        &self,
        transport: Box<dyn ControlTransport>,
        kind: TransportKind,
        endpoint: impl Into<String>,
    ) -> Result<SessionFacts> {
        let _transition = self.transition.lock().await;
        let (client, session) = RobotClient::start(transport).await?;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let facts = SessionFacts {
            generation,
            kind,
            endpoint: endpoint.into(),
            peer_id: session.peer_id,
            api_version: session.api_version,
            rotate: session.rotate,
        };
        let previous = self.session.lock().await.replace(SharedSession {
            client: Arc::new(client),
            facts: facts.clone(),
        });
        if let Some(previous) = previous {
            previous.client.rpc().close().await;
        }
        info!(
            generation,
            kind = ?facts.kind,
            endpoint = %facts.endpoint,
            "studio session connected"
        );
        Ok(facts)
    }

    pub async fn disconnect(&self) -> Option<SessionFacts> {
        let _transition = self.transition.lock().await;
        let previous = self.session.lock().await.take();
        self.generation.fetch_add(1, Ordering::SeqCst);
        match previous {
            Some(previous) => {
                previous.client.rpc().close().await;
                debug!(
                    generation = previous.facts.generation,
                    "studio session closed"
                );
                Some(previous.facts)
            }
            None => None,
        }
    }

    /// The live channels for the current session: its generation, the latest
    /// `robot.state`, and every other notification.
    pub async fn channels(
        &self,
    ) -> Option<(
        u64,
        watch::Receiver<Option<Value>>,
        broadcast::Receiver<Notification>,
    )> {
        let session = self.session.lock().await;
        let session = session.as_ref()?;
        Some((
            session.facts.generation,
            session.client.rpc().state(),
            session.client.rpc().subscribe(),
        ))
    }

    pub async fn client(&self) -> Result<Arc<RobotClient>> {
        self.session
            .lock()
            .await
            .as_ref()
            .map(|session| Arc::clone(&session.client))
            .ok_or_else(|| Error::with_code(ErrorCode::WorkspaceNoSession, "connect a robot first"))
    }

    pub async fn policies(&self) -> Result<PolicySummary> {
        let client = self.client().await?;
        let result = client.policies().await?;
        Ok(PolicySummary {
            mode: result.mode,
            enabled: result.enabled,
            slots: result.slots.into_iter().map(SlotSummary::from).collect(),
            skills: result.skills,
            change_error: result.change_error,
        })
    }

    pub async fn skills(&self) -> Result<Vec<SkillSummary>> {
        let client = self.client().await?;
        let result = client.skills().await?;
        let mut skills: Vec<SkillSummary> = result
            .skills
            .into_iter()
            .map(|skill| SkillSummary {
                name: skill.name,
                duration: skill.duration,
                overridden: skill.overridden,
                built_in: false,
            })
            .collect();
        skills.extend(result.built_in.into_iter().map(|name| SkillSummary {
            name,
            duration: None,
            overridden: false,
            built_in: true,
        }));
        Ok(skills)
    }

    pub async fn intent(&self, request: IntentRequest) -> Result<IntentOutcome> {
        let client = self.client().await?;
        let result = match request {
            IntentRequest::Stop => client.stop().await?,
            IntentRequest::Relax => client.relax().await?,
            IntentRequest::Init => client.init().await?,
            IntentRequest::Run { skill } => {
                let skill = skill.trim();
                if skill.is_empty() {
                    return Err(Error::with_code(
                        ErrorCode::WorkspaceRequest,
                        "a skill name is required",
                    ));
                }
                client.run_skill(skill).await?
            }
        };
        Ok(IntentOutcome {
            accepted: result.accepted,
            reason: result.reason,
        })
    }

    pub async fn set_skill(&self, edit: SkillEdit) -> Result<IntentOutcome> {
        let name = edit.name.trim();
        if name.is_empty() {
            return Err(Error::with_code(
                ErrorCode::WorkspaceRequest,
                "a skill name is required",
            ));
        }
        if let Some(duration) = edit.duration
            && (!duration.is_finite() || duration <= 0.0)
        {
            return Err(Error::with_code(
                ErrorCode::WorkspaceRequest,
                "a skill duration must be a positive number of seconds",
            ));
        }
        if let Some(command) = edit.command
            && command.iter().any(|value| !value.is_finite())
        {
            return Err(Error::with_code(
                ErrorCode::WorkspaceRequest,
                "a skill command must be three finite numbers",
            ));
        }
        let path = edit
            .path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(str::to_owned);
        let client = self.client().await?;
        let result = client
            .set_skill(SkillParams {
                name: name.to_owned(),
                path,
                duration: edit.duration,
                command: edit.command,
                ..SkillParams::default()
            })
            .await?;
        Ok(IntentOutcome {
            accepted: result.accepted,
            reason: result.reason,
        })
    }

    pub async fn remove_skill(&self, name: &str) -> Result<IntentOutcome> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::with_code(
                ErrorCode::WorkspaceRequest,
                "a skill name is required",
            ));
        }
        let client = self.client().await?;
        let result = client.remove_skill(name).await?;
        Ok(IntentOutcome {
            accepted: result.accepted,
            reason: result.reason,
        })
    }

    pub async fn fetch_policy(&self, request: FetchRequest) -> Result<FetchSummary> {
        let repo = request.repo.trim();
        if repo.is_empty() {
            return Err(Error::with_code(
                ErrorCode::WorkspaceRequest,
                "a policy repository is required",
            ));
        }
        let client = self.client().await?;
        let result = client
            .fetch_policy(PolicyFetchParams {
                repo: repo.to_owned(),
                revision: request.revision,
                file: request.file,
            })
            .await?;
        Ok(FetchSummary {
            path: result.path,
            repo: result.repo,
            revision: result.revision,
            commit: result.commit,
            file: result.file,
            origin: result.origin,
            name: result.name,
            description: result.description,
            kind: result.kind,
            duration_s: result.duration_s,
            schema_version: result.schema_version,
        })
    }

    /// Load one policy slot, then report what the robot actually runs. A load
    /// that is accepted but falls back is `uncertain`, not a success.
    pub async fn load_policy(&self, request: LoadPolicyRequest) -> Result<LoadOutcome> {
        let slot = request.slot.trim().to_owned();
        if slot.is_empty() {
            return Err(Error::with_code(
                ErrorCode::WorkspaceRequest,
                "a policy slot is required",
            ));
        }
        let path = match request.path {
            Some(path) => {
                let path = path.trim().to_owned();
                if path.is_empty() {
                    return Err(Error::with_code(
                        ErrorCode::WorkspaceRequest,
                        "the policy path is empty",
                    ));
                }
                if !std::path::Path::new(&path).is_absolute() {
                    return Err(Error::with_code(
                        ErrorCode::WorkspaceRequest,
                        "the robot needs an absolute policy path",
                    ));
                }
                Some(path)
            }
            None => None,
        };
        let client = self.client().await?;
        let result = client
            .load_policy(LoadPolicyParams {
                slot: Some(slot.clone()),
                path: path.clone(),
            })
            .await?;
        let mut outcome = LoadOutcome {
            accepted: result.accepted,
            reason: result.reason,
            slot: None,
            uncertain: false,
        };
        if outcome.accepted {
            let policies = client.policies().await?;
            let loaded = policies
                .slots
                .into_iter()
                .find(|summary| summary.slot == slot)
                .map(SlotSummary::from);
            outcome.uncertain = match (&path, &loaded) {
                (Some(requested), Some(summary)) => {
                    summary.path.as_deref() != Some(requested.as_str())
                }
                (Some(_), None) => true,
                (None, _) => false,
            };
            outcome.slot = loaded;
        }
        Ok(outcome)
    }
}

fn transport_for(
    request: ConnectRequest,
) -> Result<(Box<dyn ControlTransport>, TransportKind, String)> {
    match request {
        ConnectRequest::Lan { host, port } => {
            let host = host.trim();
            if host.is_empty() {
                return Err(Error::with_code(
                    ErrorCode::WorkspaceRequest,
                    "a robot address is required",
                ));
            }
            let endpoint = lan_url(host, port);
            Ok((
                Box::new(WebRtcTransport::new(endpoint.clone())),
                TransportKind::Lan,
                endpoint,
            ))
        }
        ConnectRequest::Unix { socket } => {
            let socket = socket.trim();
            if socket.is_empty() {
                return Err(Error::with_code(
                    ErrorCode::WorkspaceRequest,
                    "a socket path is required",
                ));
            }
            Ok((
                Box::new(UnixTransport::new(socket)),
                TransportKind::Unix,
                socket.to_owned(),
            ))
        }
    }
}

/// A full `ws://` address is used unchanged; otherwise the signalling port is
/// filled in, and `WebRtcTransport` supplies 8443 when neither names one.
fn lan_url(host: &str, port: Option<u16>) -> String {
    if host.contains("://") {
        return host.to_owned();
    }
    match port {
        Some(port) if port != 0 => format!("ws://{host}:{port}"),
        _ => host.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use studio_robot::transport::FakeTransport;
    use tokio::time::{Duration, timeout};

    fn answer_policies(handle: studio_robot::transport::FakeHandle) {
        tokio::spawn(async move {
            let lines = handle.wait_sent(1).await;
            let id = serde_json::from_str::<Value>(&lines[0]).unwrap()["id"]
                .as_u64()
                .unwrap();
            let reply = json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "mode": "walk",
                    "enabled": true,
                    "slots": [{"slot": "walk", "path": "walk.onnx", "origin": "official", "overridden": false}],
                    "skills": ["bow"]
                }
            });
            handle.push(reply.to_string());
        });
    }

    fn answer_load(handle: studio_robot::transport::FakeHandle, slot_path: &'static str) {
        tokio::spawn(async move {
            let lines = handle.wait_sent(1).await;
            let id = serde_json::from_str::<Value>(&lines[0]).unwrap()["id"]
                .as_u64()
                .unwrap();
            handle.push(
                json!({"jsonrpc": "2.0", "id": id, "result": {"accepted": true, "reason": null}})
                    .to_string(),
            );
            let lines = handle.wait_sent(2).await;
            let id = serde_json::from_str::<Value>(&lines[1]).unwrap()["id"]
                .as_u64()
                .unwrap();
            handle.push(
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "mode": "walk",
                        "enabled": true,
                        "slots": [{
                            "slot": "walk",
                            "path": slot_path,
                            "origin": "community",
                            "overridden": true
                        }]
                    }
                })
                .to_string(),
            );
        });
    }

    #[tokio::test]
    async fn a_policy_load_reports_what_the_slot_runs() {
        let state = StudioState::new();
        let (transport, handle) = FakeTransport::pair();
        state
            .connect_transport(Box::new(transport), TransportKind::Unix, "fake")
            .await
            .unwrap();
        answer_load(handle.clone(), "/var/lib/robot/a.onnx");
        let outcome = state
            .load_policy(LoadPolicyRequest {
                slot: "walk".to_owned(),
                path: Some("/var/lib/robot/a.onnx".to_owned()),
            })
            .await
            .unwrap();
        assert!(outcome.accepted);
        assert!(!outcome.uncertain);
        assert_eq!(
            outcome.slot.and_then(|slot| slot.path).as_deref(),
            Some("/var/lib/robot/a.onnx")
        );
        let sent = handle.wait_sent(2).await;
        let request = serde_json::from_str::<Value>(&sent[0]).unwrap();
        assert_eq!(request["method"], json!("robot.loadPolicy"));
        assert_eq!(
            request["params"],
            json!({"slot": "walk", "path": "/var/lib/robot/a.onnx"})
        );
    }

    #[tokio::test]
    async fn a_fallback_slot_makes_the_load_uncertain() {
        let state = StudioState::new();
        let (transport, handle) = FakeTransport::pair();
        state
            .connect_transport(Box::new(transport), TransportKind::Unix, "fake")
            .await
            .unwrap();
        answer_load(handle, "/var/lib/robot/official.onnx");
        let outcome = state
            .load_policy(LoadPolicyRequest {
                slot: "walk".to_owned(),
                path: Some("/var/lib/robot/a.onnx".to_owned()),
            })
            .await
            .unwrap();
        assert!(outcome.accepted);
        assert!(outcome.uncertain);
        assert_eq!(
            outcome.slot.and_then(|slot| slot.path).as_deref(),
            Some("/var/lib/robot/official.onnx")
        );
    }

    #[tokio::test]
    async fn a_blank_or_relative_load_is_refused_without_a_session() {
        let state = StudioState::new();
        let blank = state
            .load_policy(LoadPolicyRequest {
                slot: " ".to_owned(),
                path: None,
            })
            .await
            .unwrap_err();
        assert_eq!(blank.code(), ErrorCode::WorkspaceRequest);
        let relative = state
            .load_policy(LoadPolicyRequest {
                slot: "walk".to_owned(),
                path: Some("a.onnx".to_owned()),
            })
            .await
            .unwrap_err();
        assert_eq!(relative.code(), ErrorCode::WorkspaceRequest);
    }

    #[tokio::test]
    async fn a_session_serves_typed_calls_and_clears_on_disconnect() {
        let state = StudioState::new();
        let (transport, handle) = FakeTransport::pair();
        let facts = state
            .connect_transport(Box::new(transport), TransportKind::Unix, "fake")
            .await
            .unwrap();
        assert_eq!(facts.kind, TransportKind::Unix);
        assert_eq!(facts.generation, 1);
        assert_eq!(state.current().await, Some(facts.clone()));

        answer_policies(handle);
        let policies = state.policies().await.unwrap();
        assert_eq!(policies.mode, "walk");
        assert_eq!(policies.slots.len(), 1);
        assert_eq!(policies.slots[0].path.as_deref(), Some("walk.onnx"));

        let closed = state.disconnect().await.unwrap();
        assert_eq!(closed.generation, facts.generation);
        assert!(state.current().await.is_none());
        let error = state.policies().await.unwrap_err();
        assert_eq!(error.code(), ErrorCode::WorkspaceNoSession);
    }

    #[tokio::test]
    async fn live_state_and_notifications_reach_the_channels() {
        let state = StudioState::new();
        let (transport, handle) = FakeTransport::pair();
        state
            .connect_transport(Box::new(transport), TransportKind::Unix, "fake")
            .await
            .unwrap();
        let (generation, mut states, mut events) = state.channels().await.unwrap();
        assert_eq!(generation, 1);

        handle.push(
            json!({
                "jsonrpc": "2.0",
                "method": "robot.state",
                "params": {"policy": "walk"}
            })
            .to_string(),
        );
        timeout(Duration::from_secs(1), states.changed())
            .await
            .expect("a state frame")
            .unwrap();
        assert_eq!(states.borrow().as_ref().unwrap()["policy"], json!("walk"));

        let notification = timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("a notification")
            .unwrap();
        assert_eq!(notification.method, "robot.state");
    }

    #[tokio::test]
    async fn a_new_session_replaces_the_old_one() {
        let state = StudioState::new();
        let (first, _) = FakeTransport::pair();
        let (second, _) = FakeTransport::pair();
        let first = state
            .connect_transport(Box::new(first), TransportKind::Unix, "first")
            .await
            .unwrap();
        let second = state
            .connect_transport(Box::new(second), TransportKind::Unix, "second")
            .await
            .unwrap();
        assert!(second.generation > first.generation);
        assert_eq!(state.current().await.unwrap().endpoint, "second");
    }

    #[tokio::test]
    async fn a_blank_request_is_refused_before_any_transport_opens() {
        let state = StudioState::new();
        let lan = state
            .connect(ConnectRequest::Lan {
                host: "  ".to_owned(),
                port: None,
            })
            .await
            .unwrap_err();
        assert_eq!(lan.code(), ErrorCode::WorkspaceRequest);
        let unix = state
            .connect(ConnectRequest::Unix {
                socket: "".to_owned(),
            })
            .await
            .unwrap_err();
        assert_eq!(unix.code(), ErrorCode::WorkspaceRequest);
    }

    #[tokio::test]
    async fn an_empty_skill_name_is_refused() {
        let state = StudioState::new();
        let (transport, _) = FakeTransport::pair();
        state
            .connect_transport(Box::new(transport), TransportKind::Unix, "fake")
            .await
            .unwrap();
        let error = state
            .intent(IntentRequest::Run {
                skill: " ".to_owned(),
            })
            .await
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::WorkspaceRequest);
    }

    #[tokio::test]
    async fn setting_a_skill_sends_the_typed_params_and_returns_the_reply() {
        let state = StudioState::new();
        let (transport, handle) = FakeTransport::pair();
        state
            .connect_transport(Box::new(transport), TransportKind::Unix, "fake")
            .await
            .unwrap();

        let responder = handle.clone();
        tokio::spawn(async move {
            let lines = responder.wait_sent(1).await;
            let request: Value = serde_json::from_str(&lines[0]).unwrap();
            assert_eq!(request["method"], "robot.setSkill");
            assert_eq!(request["params"]["name"], "sit_toggle");
            assert_eq!(request["params"]["duration"], 2.5);
            assert!(request["params"].get("path").is_none());
            let id = request["id"].as_u64().unwrap();
            responder.push(
                json!({"jsonrpc": "2.0", "id": id, "result": {"accepted": true}}).to_string(),
            );
        });

        let outcome = state
            .set_skill(SkillEdit {
                name: " sit_toggle ".to_owned(),
                path: Some("  ".to_owned()),
                duration: Some(2.5),
                command: None,
            })
            .await
            .unwrap();
        assert!(outcome.accepted);
    }

    #[tokio::test]
    async fn a_skill_edit_is_validated_before_a_session_is_needed() {
        let state = StudioState::new();
        for edit in [
            SkillEdit {
                name: " ".to_owned(),
                ..SkillEdit::default()
            },
            SkillEdit {
                name: "bow".to_owned(),
                duration: Some(0.0),
                ..SkillEdit::default()
            },
            SkillEdit {
                name: "bow".to_owned(),
                command: Some([f64::NAN, 0.0, 0.0]),
                ..SkillEdit::default()
            },
        ] {
            let error = state.set_skill(edit).await.unwrap_err();
            assert_eq!(error.code(), ErrorCode::WorkspaceRequest);
        }
        let error = state.remove_skill(" ").await.unwrap_err();
        assert_eq!(error.code(), ErrorCode::WorkspaceRequest);
    }

    #[test]
    fn a_lan_request_fills_the_default_port_only_when_asked() {
        assert_eq!(lan_url("duck.local", None), "duck.local");
        assert_eq!(lan_url("duck.local", Some(0)), "duck.local");
        assert_eq!(lan_url("duck.local", Some(9000)), "ws://duck.local:9000");
        assert_eq!(
            lan_url("ws://duck.local:9000", Some(1234)),
            "ws://duck.local:9000"
        );
    }

    #[test]
    fn requests_serialize_with_a_tag_the_ui_can_match() {
        let lan = serde_json::to_value(ConnectRequest::Lan {
            host: "duck.local".to_owned(),
            port: Some(9000),
        })
        .unwrap();
        assert_eq!(
            lan,
            json!({"kind": "lan", "host": "duck.local", "port": 9000})
        );
        let unix = serde_json::to_value(ConnectRequest::Unix {
            socket: "/tmp/robotd.sock".to_owned(),
        })
        .unwrap();
        assert_eq!(unix, json!({"kind": "unix", "socket": "/tmp/robotd.sock"}));
    }
}
