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

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SkillEdit {
    pub name: String,
    pub path: Option<String>,
    pub duration: Option<f64>,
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

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SimRequest {
    pub rl_root: String,
    pub robotd: String,
    pub params: String,
    pub scene: Option<String>,
    pub ort: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SimFacts {
    pub body_port: u16,
    pub socket: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SimStart {
    pub simulation: SimFacts,
    pub session: Option<SessionFacts>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SimStopped {
    pub session: Option<SessionFacts>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SimPhase {
    #[default]
    Stopped,
    Running,
    Failed,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SimLogs {
    pub body: Vec<String>,
    pub robot: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SimStatus {
    pub running: bool,
    pub body: SimPhase,
    pub robot: SimPhase,
    pub body_health: bool,
    pub robot_health: bool,
    pub facts: Option<SimFacts>,
    pub logs: SimLogs,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelShape {
    pub path: String,
    pub contract: String,
    pub observation: usize,
    pub action: usize,
    pub recurrent: bool,
    pub layers: Option<usize>,
    pub hidden: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecordingStarted {
    pub path: String,
    pub generation: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecordingSummary {
    pub path: String,
    pub rows: u64,
}

#[derive(Serialize)]
struct ConnectArgs {
    request: ConnectRequest,
}

#[derive(Serialize)]
struct IntentArgs {
    request: IntentRequest,
}

#[derive(Serialize)]
struct SimArgs {
    request: SimRequest,
}

#[derive(Serialize)]
struct ModelArgs {
    path: String,
}

#[derive(Serialize)]
struct RecordingArgs {
    path: String,
}

#[derive(Serialize)]
struct SkillArgs {
    request: SkillEdit,
}

#[derive(Serialize)]
struct RemoveSkillArgs {
    name: String,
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

pub async fn set_skill(request: SkillEdit) -> Result<IntentOutcome, UiError> {
    invoke("robot_set_skill", SkillArgs { request }).await
}

pub async fn remove_skill(name: String) -> Result<IntentOutcome, UiError> {
    invoke("robot_remove_skill", RemoveSkillArgs { name }).await
}

pub async fn sim_start(request: SimRequest) -> Result<SimStart, UiError> {
    invoke("sim_start", SimArgs { request }).await
}

pub async fn sim_stop() -> Result<SimStopped, UiError> {
    invoke_no_args("sim_stop").await
}

pub async fn sim_status() -> Result<SimStatus, UiError> {
    invoke_no_args("sim_status").await
}

pub async fn inspect_model(path: String) -> Result<ModelShape, UiError> {
    invoke("inspect_model", ModelArgs { path }).await
}

pub async fn start_recording(path: String) -> Result<RecordingStarted, UiError> {
    invoke("start_recording", RecordingArgs { path }).await
}

pub async fn stop_recording() -> Result<Option<RecordingSummary>, UiError> {
    invoke_no_args("stop_recording").await
}

/// Where a training run executes, mirroring `studio_runtime::TrainingTarget`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TrainingTarget {
    Local { uv: String, root: String },
    Ssh { host: String, root: String },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrainingResume {
    pub run: String,
    pub checkpoint: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrainingRequest {
    pub target: TrainingTarget,
    pub task: String,
    pub iterations: u32,
    pub num_envs: u32,
    pub seed: u64,
    pub save_interval: u32,
    pub resume: Option<TrainingResume>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TrainingPhase {
    #[default]
    Running,
    Stopped,
    Failed,
    Interrupted,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrainingRecord {
    pub id: String,
    pub task: String,
    pub target: TrainingTarget,
    pub iterations: u32,
    pub num_envs: u32,
    pub seed: u64,
    pub save_interval: u32,
    pub run_name: String,
    pub started_at: u64,
    pub finished_at: Option<u64>,
    pub phase: TrainingPhase,
    pub log_file: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrainingProgress {
    pub iteration: Option<u32>,
    pub total: Option<u32>,
    pub mean_reward: Option<f64>,
    pub mean_episode_length: Option<f64>,
    pub eta: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CurvePoint {
    pub iteration: u32,
    pub reward: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrainingView {
    pub record: TrainingRecord,
    pub progress: TrainingProgress,
    pub curve: Vec<CurvePoint>,
    pub logs: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrainingStatus {
    pub running: bool,
    pub view: Option<TrainingView>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    pub record: TrainingRecord,
    pub progress: TrainingProgress,
    pub curve: Vec<CurvePoint>,
    pub checkpoints: Vec<u32>,
    pub logs: Vec<String>,
}

#[derive(Serialize)]
struct TrainingTargetArgs {
    target: TrainingTarget,
}

#[derive(Serialize)]
struct TrainingStartArgs {
    request: TrainingRequest,
}

#[derive(Serialize)]
struct TrainingJobArgs {
    id: String,
}

pub async fn training_tasks(target: TrainingTarget) -> Result<Vec<String>, UiError> {
    invoke("training_tasks", TrainingTargetArgs { target }).await
}

pub async fn training_start(request: TrainingRequest) -> Result<TrainingView, UiError> {
    invoke("training_start", TrainingStartArgs { request }).await
}

pub async fn training_stop() -> Result<Option<TrainingView>, UiError> {
    invoke_no_args("training_stop").await
}

pub async fn training_status() -> Result<TrainingStatus, UiError> {
    invoke_no_args("training_status").await
}

pub async fn training_checkpoints() -> Result<Vec<u32>, UiError> {
    invoke_no_args("training_checkpoints").await
}

pub async fn training_history() -> Result<Vec<TrainingRecord>, UiError> {
    invoke_no_args("training_history").await
}

pub async fn training_job(id: String) -> Result<JobView, UiError> {
    invoke("training_job", TrainingJobArgs { id }).await
}
