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

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedModel {
    pub path: String,
    pub kind: ModelKind,
    pub task: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewerSlot {
    pub path: String,
    pub task: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewerSlots {
    pub walking: Option<ViewerSlot>,
    pub standing: Option<ViewerSlot>,
    pub sitstand: Option<ViewerSlot>,
    pub ground_pick: Option<ViewerSlot>,
    pub kick_left: Option<ViewerSlot>,
    pub kick_right: Option<ViewerSlot>,
}

impl ViewerSlots {
    pub fn set(&mut self, index: usize, slot: ViewerSlot) {
        let slot = Some(slot);
        match index {
            0 => self.walking = slot,
            1 => self.standing = slot,
            2 => self.sitstand = slot,
            3 => self.ground_pick = slot,
            4 => self.kick_left = slot,
            _ => self.kick_right = slot,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewerRequest {
    pub rl_root: String,
    pub slots: ViewerSlots,
    pub scene: Option<String>,
    pub save_csv: Option<String>,
    pub record_seconds: Option<u64>,
    pub colorway: Option<String>,
    pub lin_vel_x: Option<f64>,
    pub lin_vel_y: Option<f64>,
    pub ang_vel_z: Option<f64>,
    pub new_cmd_obs: bool,
    pub no_bam: bool,
    pub python: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ViewerFacts {
    pub pid: u32,
    pub width: u32,
    pub height: u32,
    pub command: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ViewerStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub time: f64,
    pub logs: Vec<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ViewerDefaults {
    pub project: Option<String>,
    pub models: Vec<Option<String>>,
    pub scene: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CameraInput {
    pub orbit_x: f64,
    pub orbit_y: f64,
    pub pan_x: f64,
    pub pan_y: f64,
    pub zoom: f64,
    pub reset: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ViewerInput {
    pub command: String,
    pub args: Vec<serde_json::Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FramePayload {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub time: f64,
    pub jpeg: String,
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

/// Where a training run executes, mirroring `studio_runtime::TrainingTarget`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TrainingTarget {
    Local { uv: String, root: String },
    Ssh { host: String, root: String },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[serde(untagged)]
pub enum TrainingResume {
    Run { run: String, checkpoint: String },
    File { path: String },
    Upload { local_file: String },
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
    Completed,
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

#[derive(Serialize)]
pub struct CloudConnection {
    pub address: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub remember: bool,
}
pub async fn training_connect(request: CloudConnection) -> Result<String, UiError> {
    invoke("training_connect", request).await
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

/// The robot's answer to a policy load and the slot as it now stands.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoadPolicyRequest {
    pub slot: String,
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoadOutcome {
    pub accepted: bool,
    pub reason: Option<String>,
    pub slot: Option<SlotSummary>,
    pub uncertain: bool,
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

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ModelKind {
    #[default]
    Checkpoint,
    Onnx,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ModelOrigin {
    #[default]
    Imported,
    Exported,
    Fetched,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelContract {
    pub name: String,
    pub observation: usize,
    pub action: usize,
    pub recurrent: bool,
    pub layers: Option<usize>,
    pub hidden: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelRecord {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub slot: Option<studio_core::domain::ModelSlot>,
    pub file: String,
    pub kind: ModelKind,
    pub bytes: u64,
    pub sha256: String,
    pub imported_at: u64,
    pub origin: ModelOrigin,
    pub source: Option<String>,
    pub task: Option<String>,
    pub published: Option<String>,
    pub contract: Option<ModelContract>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    pub target: TrainingTarget,
    pub task: String,
    pub checkpoint: String,
    pub wandb_run_path: Option<String>,
    pub save_path: Option<String>,
    #[serde(default)]
    pub motion_file: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PublishKind {
    #[default]
    Episodic,
    Perpetual,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishRequest {
    pub root: String,
    pub uv: String,
    pub id: String,
    pub repo: String,
    pub kind: PublishKind,
    pub duration_s: Option<f64>,
}

#[derive(Serialize)]
struct ModelsListArgs {
    query: Option<String>,
}

#[derive(Serialize)]
struct ModelPathArgs {
    path: String,
    name: Option<String>,
    slot: Option<studio_core::domain::ModelSlot>,
}

#[derive(Serialize)]
struct ModelRenameArgs {
    id: String,
    name: String,
}

#[derive(Serialize)]
struct ModelIdArgs {
    id: String,
}

#[derive(Serialize)]
struct ModelsResolveArgs {
    ids: Vec<String>,
}

#[derive(Serialize)]
struct ModelExportArgs {
    request: ExportRequest,
}

#[derive(Serialize)]
struct ModelPublishArgs {
    request: PublishRequest,
}

#[derive(Serialize)]
struct LoadPolicyArgs {
    request: LoadPolicyRequest,
}

#[derive(Serialize)]
struct FetchArgs {
    request: FetchRequest,
}

pub async fn models_list(query: Option<String>) -> Result<Vec<ModelRecord>, UiError> {
    invoke("models_list", ModelsListArgs { query }).await
}

pub async fn training_import_checkpoint(
    id: String,
    iteration: u32,
) -> Result<ModelRecord, UiError> {
    #[derive(Serialize)]
    struct Args {
        id: String,
        iteration: u32,
    }
    invoke("training_import_checkpoint", Args { id, iteration }).await
}

#[derive(Serialize)]
struct ProjectArgs {
    project: String,
}
pub async fn model_checkpoint_candidates(project: String) -> Result<Vec<String>, UiError> {
    invoke("model_checkpoint_candidates", ProjectArgs { project }).await
}
pub async fn export_runtime_folder() -> Result<String, UiError> {
    invoke_no_args("export_runtime_folder").await
}

pub async fn export_runtime_progress() -> Result<Option<u8>, UiError> {
    invoke_no_args("export_runtime_progress").await
}
pub async fn export_runtime_pause() -> Result<(), UiError> {
    invoke_no_args("export_runtime_pause").await
}
pub async fn export_runtime_install(location: String) -> Result<Option<String>, UiError> {
    #[derive(Serialize)]
    struct Args {
        location: String,
    }
    invoke("export_runtime_install", Args { location }).await
}

pub async fn model_project_tasks(project: String) -> Result<Vec<String>, UiError> {
    invoke("model_project_tasks", ProjectArgs { project }).await
}

pub async fn model_choose_file(
    kind: studio_core::domain::ModelFileChoice,
) -> Result<Option<String>, UiError> {
    #[derive(Serialize)]
    struct Args {
        kind: studio_core::domain::ModelFileChoice,
    }
    invoke("model_choose_file", Args { kind }).await
}

pub async fn model_import(
    path: String,
    name: Option<String>,
    slot: Option<studio_core::domain::ModelSlot>,
) -> Result<ModelRecord, UiError> {
    invoke("model_import", ModelPathArgs { path, name, slot }).await
}

pub async fn model_set_slot(
    id: String,
    slot: studio_core::domain::ModelSlot,
) -> Result<ModelRecord, UiError> {
    #[derive(Serialize)]
    struct Args {
        id: String,
        slot: studio_core::domain::ModelSlot,
    }
    invoke("model_set_slot", Args { id, slot }).await
}

pub async fn model_rename(id: String, name: String) -> Result<ModelRecord, UiError> {
    invoke("model_rename", ModelRenameArgs { id, name }).await
}

pub async fn model_delete(id: String) -> Result<(), UiError> {
    invoke("model_delete", ModelIdArgs { id }).await
}

pub async fn model_path(id: String) -> Result<String, UiError> {
    invoke("model_path", ModelIdArgs { id }).await
}

pub async fn models_resolve(ids: Vec<String>) -> Result<Vec<ResolvedModel>, UiError> {
    invoke("models_resolve", ModelsResolveArgs { ids }).await
}

pub async fn model_export(request: ExportRequest) -> Result<ModelRecord, UiError> {
    invoke("model_export", ModelExportArgs { request }).await
}

pub async fn model_publish(request: PublishRequest) -> Result<ModelRecord, UiError> {
    invoke("model_publish", ModelPublishArgs { request }).await
}

pub async fn robot_load_policy(request: LoadPolicyRequest) -> Result<LoadOutcome, UiError> {
    invoke("robot_load_policy", LoadPolicyArgs { request }).await
}

pub async fn fetch_policy(request: FetchRequest) -> Result<FetchSummary, UiError> {
    invoke("fetch_policy", FetchArgs { request }).await
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Profile {
    pub name: String,
}

#[derive(Serialize)]
struct ProfileSaveArgs {
    name: String,
}

pub async fn profile_get() -> Result<Profile, UiError> {
    invoke_no_args("profile_get").await
}

pub async fn profile_save(name: String) -> Result<Profile, UiError> {
    invoke("profile_save", ProfileSaveArgs { name }).await
}

#[derive(Serialize)]
struct ViewerStartArgs {
    request: ViewerRequest,
}

pub async fn viewer_start(request: ViewerRequest) -> Result<ViewerFacts, UiError> {
    invoke("viewer_start", ViewerStartArgs { request }).await
}

pub async fn viewer_preview(request: ViewerRequest) -> Result<String, UiError> {
    invoke("viewer_preview", ViewerStartArgs { request }).await
}

pub async fn product_thumbnail() -> Result<Option<String>, UiError> {
    invoke_no_args("product_thumbnail").await
}

pub async fn viewer_defaults() -> Result<ViewerDefaults, UiError> {
    invoke_no_args("viewer_defaults").await
}

pub async fn viewer_stop() -> Result<(), UiError> {
    invoke_no_args("viewer_stop").await
}

pub async fn viewer_status() -> Result<ViewerStatus, UiError> {
    invoke_no_args("viewer_status").await
}

#[derive(Serialize)]
struct CameraArgs {
    request: CameraInput,
}

pub async fn viewer_camera(input: CameraInput) -> Result<(), UiError> {
    invoke("viewer_camera", CameraArgs { request: input }).await
}

#[derive(Serialize)]
struct ViewerInputArgs {
    request: ViewerInput,
}

pub async fn viewer_input(input: ViewerInput) -> Result<(), UiError> {
    invoke("viewer_input", ViewerInputArgs { request: input }).await
}

pub async fn listen_frames<F>(on_frame: F) -> Result<(), UiError>
where
    F: FnMut(FramePayload) + 'static,
{
    crate::tauri::listen("sim-frame", on_frame).await
}

#[derive(Clone, Deserialize)]
pub struct DeviceModel {
    pub id: String,
    pub path: String,
    pub sha256: String,
}
#[derive(Serialize)]
struct DeviceAddress {
    host: String,
    port: u16,
}
pub async fn deployment_inspect(host: String, port: u16) -> Result<Vec<DeviceModel>, UiError> {
    invoke("deployment_inspect", DeviceAddress { host, port }).await
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceApply {
    host: String,
    port: u16,
    slot: studio_core::domain::ModelSlot,
    model_id: Option<String>,
}
pub async fn deployment_apply(
    host: String,
    port: u16,
    slot: studio_core::domain::ModelSlot,
    model_id: Option<String>,
) -> Result<DeviceModel, UiError> {
    invoke(
        "deployment_apply",
        DeviceApply {
            host,
            port,
            slot,
            model_id,
        },
    )
    .await
}
#[derive(Clone, Deserialize)]
pub struct NearbyRobot {
    pub name: String,
    pub address: Option<String>,
    pub needs_wifi: bool,
}
#[derive(Clone, Deserialize)]
pub struct ScanReport {
    pub devices: usize,
    pub unnamed: usize,
    pub robots: Vec<NearbyRobot>,
}
pub async fn nearby_robots() -> Result<ScanReport, UiError> {
    invoke_no_args("nearby_robots").await
}
#[derive(Clone, Default, Deserialize)]
pub struct WifiReport {
    #[serde(default)]
    pub networks: Vec<String>,
    pub state: Option<String>,
    pub ip4: Option<String>,
    pub ssid: Option<String>,
}
#[derive(Serialize)]
pub struct WifiArgs {
    pub name: String,
    pub action: &'static str,
    pub ssid: String,
    pub password: String,
    pub pin: String,
    pub setup: String,
}
pub async fn robot_wifi(args: WifiArgs) -> Result<WifiReport, UiError> {
    invoke("robot_wifi", args).await
}
