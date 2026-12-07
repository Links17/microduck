//! Typed mirrors of the Tauri command payloads, plus the call wrappers.
//!
//! These types are the UI's whole view of the robot. They carry no protocol
//! literals: `src-tauri` owns the `duck-ipc-proto` mapping.

use serde::{Deserialize, Serialize};

use crate::tauri::{UiError, invoke, invoke_no_args};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConnectRequest {
    Lan {
        host: String,
        #[serde(default)]
        port: Option<u16>,
    },
    Unix {
        socket: String,
    },
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TransportKind {
    #[default]
    Lan,
    Unix,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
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

/// The subset of `robot.state` the Connect panel shows. Unknown fields are
/// ignored, so a newer daemon cannot break the shell.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct RobotStateView {
    pub t: f64,
    pub policy: String,
    #[serde(rename = "move")]
    pub movement: MoveView,
    pub safety: SafetyView,
    #[serde(rename = "loop")]
    pub control_loop: LoopView,
    pub joints: Vec<f64>,
    pub targets: Vec<f64>,
    pub odom: OdomView,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct MoveView {
    pub requested: [f64; 3],
    pub applied: [f64; 3],
    pub limited_by: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SafetyView {
    pub fallen: bool,
    pub limp: bool,
    pub gravity: [f64; 3],
    pub gain: Option<u16>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct LoopView {
    pub hz: f64,
    pub missed: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct OdomView {
    pub position: [f64; 3],
    pub yaw: f64,
}

#[derive(Serialize)]
struct ConnectArgs {
    request: ConnectRequest,
}

#[derive(Serialize)]
struct IntentArgs {
    request: IntentRequest,
}

pub async fn connect(request: ConnectRequest) -> Result<SessionFacts, UiError> {
    invoke("connect", ConnectArgs { request }).await
}

pub async fn disconnect() -> Result<Option<SessionFacts>, UiError> {
    invoke_no_args("disconnect").await
}

pub async fn session() -> Result<Option<SessionFacts>, UiError> {
    invoke_no_args("session").await
}

pub async fn policies() -> Result<PolicySummary, UiError> {
    invoke_no_args("robot_policies").await
}

pub async fn skills() -> Result<Vec<SkillSummary>, UiError> {
    invoke_no_args("robot_skills").await
}

pub async fn intent(request: IntentRequest) -> Result<IntentOutcome, UiError> {
    invoke("robot_intent", IntentArgs { request }).await
}
