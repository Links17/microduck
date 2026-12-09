//! The Tauri command boundary. Each command is a thin wrapper over
//! [`StudioState`]; the UI never sees a JSON-RPC envelope.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use serde_json::json;
use studio_core::model;
use studio_core::{Error, ErrorCode};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::broadcast;
use tracing::{debug, warn};

use crate::environment::{self, EnvironmentFact, EnvironmentRequest};
use crate::models::ModelState;
use crate::profile::{Profile, ProfileState};
use crate::recording::{RecorderState, RecordingStarted, RecordingSummary};
use crate::session::{
    ConnectRequest, FetchRequest, FetchSummary, IntentOutcome, IntentRequest, LoadOutcome,
    LoadPolicyRequest, PolicySummary, SessionFacts, SkillEdit, SkillSummary, StudioState,
};
use crate::simulation::{SimFacts, SimRequest, SimState, SimStatus};
use crate::training::{
    JobView, TrainingRecord, TrainingRequest, TrainingState, TrainingStatus, TrainingView,
};
use crate::viewer::{
    CameraInput, FRAME_EVENT, FrameSink, ViewerDefaults, ViewerFacts, ViewerInput, ViewerRequest,
    ViewerState, ViewerStatus,
};
use studio_runtime::{ExportRequest, ModelRecord, PublishRequest, TrainingTarget};

/// A failure the UI can show as `[code] message`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandError {
    pub code: u32,
    pub message: String,
}

impl From<Error> for CommandError {
    fn from(error: Error) -> Self {
        Self {
            code: error.code().as_u32(),
            message: error.to_string(),
        }
    }
}

#[tauri::command]
pub async fn connect(
    app: AppHandle,
    state: State<'_, StudioState>,
    request: ConnectRequest,
) -> Result<SessionFacts, CommandError> {
    let facts = state.connect(request).await?;
    start_forwarding(&app, state.inner(), facts.generation).await?;
    Ok(facts)
}

#[tauri::command]
pub async fn disconnect(
    state: State<'_, StudioState>,
) -> Result<Option<SessionFacts>, CommandError> {
    Ok(state.disconnect().await)
}

#[tauri::command]
pub async fn session(state: State<'_, StudioState>) -> Result<Option<SessionFacts>, CommandError> {
    Ok(state.current().await)
}

#[tauri::command]
pub async fn robot_policies(state: State<'_, StudioState>) -> Result<PolicySummary, CommandError> {
    Ok(state.policies().await?)
}

#[tauri::command]
pub async fn robot_skills(
    state: State<'_, StudioState>,
) -> Result<Vec<SkillSummary>, CommandError> {
    Ok(state.skills().await?)
}

#[tauri::command]
pub async fn robot_intent(
    state: State<'_, StudioState>,
    request: IntentRequest,
) -> Result<IntentOutcome, CommandError> {
    Ok(state.intent(request).await?)
}

#[tauri::command]
pub async fn robot_set_skill(
    state: State<'_, StudioState>,
    request: SkillEdit,
) -> Result<IntentOutcome, CommandError> {
    Ok(state.set_skill(request).await?)
}

#[tauri::command]
pub async fn robot_remove_skill(
    state: State<'_, StudioState>,
    name: String,
) -> Result<IntentOutcome, CommandError> {
    Ok(state.remove_skill(&name).await?)
}

#[tauri::command]
pub async fn fetch_policy(
    state: State<'_, StudioState>,
    request: FetchRequest,
) -> Result<FetchSummary, CommandError> {
    Ok(state.fetch_policy(request).await?)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimStart {
    pub simulation: SimFacts,
    pub session: Option<SessionFacts>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimStopped {
    pub session: Option<SessionFacts>,
}

#[tauri::command]
pub async fn sim_start(
    app: AppHandle,
    state: State<'_, StudioState>,
    sims: State<'_, SimState>,
    request: SimRequest,
) -> Result<SimStart, CommandError> {
    let state = state.inner().clone();
    let sims = sims.inner().clone();
    let start = sims.clone();
    let facts = blocking(move || start.start(request)).await?;

    let session = match state
        .connect(ConnectRequest::Unix {
            socket: facts.socket.clone(),
        })
        .await
    {
        Ok(session) => session,
        Err(error) => {
            let _ = blocking(move || sims.stop()).await;
            return Err(error.into());
        }
    };
    start_forwarding(&app, &state, session.generation).await?;
    Ok(SimStart {
        simulation: facts,
        session: Some(session),
    })
}

#[tauri::command]
pub async fn sim_stop(
    state: State<'_, StudioState>,
    sims: State<'_, SimState>,
) -> Result<SimStopped, CommandError> {
    let sims = sims.inner().clone();
    let socket = {
        let sims = sims.clone();
        blocking(move || sims.socket()).await?
    };
    if let Some(socket) = socket {
        let current = state.current().await;
        let sim_session = current.is_some_and(|facts| {
            facts.kind == crate::session::TransportKind::Unix && facts.endpoint == socket
        });
        if sim_session {
            state.disconnect().await;
        }
    }
    blocking(move || sims.stop()).await?;
    Ok(SimStopped {
        session: state.current().await,
    })
}

#[tauri::command]
pub async fn sim_status(sims: State<'_, SimState>) -> Result<SimStatus, CommandError> {
    let sims = sims.inner().clone();
    blocking(move || sims.status()).await
}

/// What the static model gate accepted.
#[derive(Clone, Debug, Serialize)]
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

const MAX_MODEL_BYTES: u64 = 64 * 1024 * 1024;

#[tauri::command]
pub async fn inspect_model(path: String) -> Result<ModelShape, CommandError> {
    let path = PathBuf::from(path.trim());
    blocking(move || inspect(&path)).await
}

fn inspect(path: &Path) -> studio_core::Result<ModelShape> {
    let metadata = std::fs::metadata(path).map_err(|error| model_error(path, error))?;
    if metadata.len() > MAX_MODEL_BYTES {
        return Err(Error::with_code(
            ErrorCode::ModelInvalid,
            format!(
                "{} is {} bytes; the policy gate reads at most {MAX_MODEL_BYTES}",
                path.display(),
                metadata.len()
            ),
        ));
    }
    let bytes = std::fs::read(path).map_err(|error| model_error(path, error))?;
    let parsed = model::parse(&bytes)?;
    let shape = model::check(&parsed)?;
    Ok(ModelShape {
        path: path.to_string_lossy().into_owned(),
        contract: shape.contract.name.to_owned(),
        observation: shape.contract.observation,
        action: shape.contract.action,
        recurrent: shape.recurrent,
        layers: shape.state.map(|state| state.layers),
        hidden: shape.state.map(|state| state.hidden),
    })
}

fn model_error(path: &Path, error: std::io::Error) -> Error {
    Error::with_code(
        ErrorCode::ModelInvalid,
        format!("reading {}: {error}", path.display()),
    )
}

#[tauri::command]
pub async fn start_recording(
    state: State<'_, StudioState>,
    recorder: State<'_, RecorderState>,
    path: String,
) -> Result<RecordingStarted, CommandError> {
    let path = path.trim();
    if path.is_empty() {
        return Err(
            Error::with_code(ErrorCode::WorkspaceRequest, "a recording path is required").into(),
        );
    }
    let Some((generation, states, _)) = state.channels().await else {
        return Err(Error::with_code(
            ErrorCode::WorkspaceNoSession,
            "connect a robot before recording",
        )
        .into());
    };
    Ok(recorder
        .start(generation, states, PathBuf::from(path))
        .await?)
}

#[tauri::command]
pub async fn stop_recording(
    recorder: State<'_, RecorderState>,
) -> Result<Option<RecordingSummary>, CommandError> {
    Ok(recorder.stop().await?)
}

#[tauri::command]
pub async fn environment_check(
    request: EnvironmentRequest,
) -> Result<Vec<EnvironmentFact>, CommandError> {
    blocking(move || environment::check(&request)).await
}

#[tauri::command]
pub async fn profile_get(state: State<'_, ProfileState>) -> Result<Profile, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.get()).await
}

#[tauri::command]
pub async fn profile_save(
    state: State<'_, ProfileState>,
    name: String,
) -> Result<Profile, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.save(&name)).await
}

#[tauri::command]
pub async fn robot_load_policy(
    state: State<'_, StudioState>,
    request: LoadPolicyRequest,
) -> Result<LoadOutcome, CommandError> {
    Ok(state.load_policy(request).await?)
}

#[tauri::command]
pub async fn model_checkpoint_candidates(
    project: std::path::PathBuf,
) -> Result<Vec<std::path::PathBuf>, CommandError> {
    blocking(move || studio_runtime::training::project_checkpoints(&project)).await
}

#[tauri::command]
pub fn export_runtime_folder() -> std::path::PathBuf {
    crate::workspace::export_runtime_folder()
}

#[tauri::command]
pub fn export_runtime_progress(
    transfer: State<'_, std::sync::Arc<studio_runtime::export_runtime::Download>>,
) -> Option<u8> {
    transfer.progress()
}

#[tauri::command]
pub fn export_runtime_pause(
    transfer: State<'_, std::sync::Arc<studio_runtime::export_runtime::Download>>,
) {
    transfer.pause();
}

#[tauri::command]
pub async fn export_runtime_install(
    transfer: State<'_, std::sync::Arc<studio_runtime::export_runtime::Download>>,
    location: std::path::PathBuf,
) -> Result<Option<std::path::PathBuf>, CommandError> {
    let transfer = transfer.inner().clone();
    blocking(move || {
        let Some(project) = studio_runtime::export_runtime::install(&location, &transfer)? else {
            return Ok(None);
        };
        let dir = crate::workspace::data_dir();
        let fail = |e: std::io::Error| {
            studio_core::Error::with_code(ErrorCode::WorkspaceState, e.to_string())
        };
        std::fs::create_dir_all(&dir).map_err(fail)?;
        let pointer = tempfile::NamedTempFile::new_in(&dir).map_err(fail)?;
        serde_json::to_writer(pointer.as_file(), &location)
            .map_err(std::io::Error::from)
            .map_err(fail)?;
        pointer
            .persist(dir.join("export-location.json"))
            .map_err(|e| fail(e.error))?;
        Ok(Some(project))
    })
    .await
}

#[tauri::command]
pub async fn model_project_tasks(project: std::path::PathBuf) -> Result<Vec<String>, CommandError> {
    blocking(move || studio_runtime::project_tasks(&project)).await
}

#[tauri::command]
pub async fn model_choose_file(kind: studio_core::domain::ModelFileChoice) -> Option<String> {
    use studio_core::domain::ModelFileChoice::*;
    let dialog = rfd::AsyncFileDialog::new();
    let file = match kind {
        Import => {
            dialog
                .add_filter("Model", &["pt", "onnx"])
                .pick_file()
                .await
        }
        Checkpoint => dialog.add_filter("Checkpoint", &["pt"]).pick_file().await,
        Motion => dialog.add_filter("Motion", &["npz"]).pick_file().await,
        SaveOnnx => dialog.add_filter("ONNX", &["onnx"]).save_file().await,
        Project => dialog.pick_folder().await,
    };
    file.map(|handle| handle.path().to_string_lossy().into_owned())
}

#[tauri::command]
pub async fn simulation_model_bytes(
    state: State<'_, ModelState>,
    id: String,
) -> Result<tauri::ipc::Response, CommandError> {
    let state = state.inner().clone();
    blocking(move || {
        let model = state.resolve(&id)?;
        Ok(tauri::ipc::Response::new(std::fs::read(model.path)?))
    })
    .await
}

#[tauri::command]
pub async fn models_list(
    state: State<'_, ModelState>,
    query: Option<String>,
) -> Result<Vec<ModelRecord>, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.list(query)).await
}

#[tauri::command]
pub async fn model_import(
    state: State<'_, ModelState>,
    path: String,
    name: Option<String>,
    slot: Option<studio_core::domain::ModelSlot>,
) -> Result<ModelRecord, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.import_named(&path, name.as_deref(), slot)).await
}

#[tauri::command]
pub async fn training_import_checkpoint(
    training: State<'_, TrainingState>,
    models: State<'_, ModelState>,
    id: String,
    iteration: u32,
) -> Result<ModelRecord, CommandError> {
    let training = training.inner().clone();
    let models = models.inner().clone();
    blocking(move || {
        let (path, task) = training.checkpoint(&id, iteration)?;
        models.import_checkpoint(&path, task)
    })
    .await
}

#[tauri::command]
pub async fn model_set_slot(
    state: State<'_, ModelState>,
    id: String,
    slot: studio_core::domain::ModelSlot,
) -> Result<ModelRecord, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.set_slot(&id, slot)).await
}

#[tauri::command]
pub async fn model_rename(
    state: State<'_, ModelState>,
    id: String,
    name: String,
) -> Result<ModelRecord, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.rename(&id, &name)).await
}

#[tauri::command]
pub async fn model_delete(state: State<'_, ModelState>, id: String) -> Result<(), CommandError> {
    let state = state.inner().clone();
    blocking(move || state.delete(&id)).await
}

#[tauri::command]
pub async fn model_path(state: State<'_, ModelState>, id: String) -> Result<String, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.path(&id)).await
}

#[tauri::command]
pub async fn models_resolve(
    state: State<'_, ModelState>,
    ids: Vec<String>,
) -> Result<Vec<crate::models::ResolvedModel>, CommandError> {
    let state = state.inner().clone();
    blocking(move || {
        ids.iter()
            .map(|id| state.resolve(id))
            .collect::<studio_core::Result<Vec<_>>>()
    })
    .await
}

#[tauri::command]
pub async fn model_export(
    state: State<'_, ModelState>,
    request: ExportRequest,
) -> Result<ModelRecord, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.export(&request)).await
}

#[tauri::command]
pub async fn model_publish(
    state: State<'_, ModelState>,
    request: PublishRequest,
) -> Result<ModelRecord, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.publish(&request)).await
}

#[tauri::command]
pub async fn training_connect(
    address: String,
    port: u16,
    user: String,
    password: String,
    remember: bool,
) -> Result<String, CommandError> {
    blocking(move || {
        studio_runtime::training_ssh::connect(&address, port, &user, password, remember)
    })
    .await
}

#[tauri::command]
pub async fn training_tasks(
    state: State<'_, TrainingState>,
    target: TrainingTarget,
) -> Result<Vec<String>, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.tasks(&target)).await
}

#[tauri::command]
pub async fn training_start(
    state: State<'_, TrainingState>,
    request: TrainingRequest,
) -> Result<TrainingView, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.start(request)).await
}

#[tauri::command]
pub async fn training_stop(
    state: State<'_, TrainingState>,
) -> Result<Option<TrainingView>, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.stop()).await
}

#[tauri::command]
pub async fn training_status(
    state: State<'_, TrainingState>,
) -> Result<TrainingStatus, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.status()).await
}

#[tauri::command]
pub async fn training_checkpoints(
    state: State<'_, TrainingState>,
) -> Result<Vec<u32>, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.checkpoints()).await
}

#[tauri::command]
pub async fn training_history(
    state: State<'_, TrainingState>,
) -> Result<Vec<TrainingRecord>, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.history()).await
}

#[tauri::command]
pub async fn training_job(
    state: State<'_, TrainingState>,
    id: String,
) -> Result<JobView, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.job(&id)).await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> studio_core::Result<T> + Send + 'static,
) -> std::result::Result<T, CommandError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| CommandError {
            code: ErrorCode::Internal.as_u32(),
            message: format!("background task failed: {error}"),
        })?
        .map_err(Into::into)
}

/// Forward the session's live channels to the webview until a newer session
/// replaces it. State arrives as `robot-state`; everything else as
/// `robot-notification`.
async fn start_forwarding(
    app: &AppHandle,
    state: &StudioState,
    generation: u64,
) -> Result<(), CommandError> {
    let Some((current, mut states, mut events)) = state.channels().await else {
        return Ok(());
    };
    if current != generation {
        return Ok(());
    }
    let app = app.clone();
    let state = state.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                changed = states.changed() => {
                    if changed.is_err() || state.generation() != generation {
                        break;
                    }
                    if let Some(snapshot) = states.borrow_and_update().clone() {
                        let _ = app.emit("robot-state", snapshot);
                    }
                }
                event = events.recv() => match event {
                    Ok(notification) if notification.method != "robot.state" => {
                        let _ = app.emit(
                            "robot-notification",
                            json!({
                                "method": notification.method,
                                "params": notification.params,
                            }),
                        );
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(missed)) => {
                        warn!(missed, "robot notification stream lagged");
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
        debug!(generation, "robot event forwarder stopped");
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../duck-control/tests/fixtures")
            .join(name)
    }

    #[test]
    fn the_daemon_fixture_passes_through_the_command_path() {
        let shape = inspect(&fixture("lstm.onnx")).unwrap();
        assert_eq!(shape.contract, "legacy");
        assert_eq!(shape.observation, 61);
        assert_eq!(shape.action, 14);
        assert!(shape.recurrent);
        assert_eq!(shape.layers, Some(1));
        assert_eq!(shape.hidden, Some(2));
    }

    #[test]
    fn a_wrong_width_fixture_is_refused_with_both_contracts() {
        let error = inspect(&fixture("bad_width.onnx")).unwrap_err();
        assert_eq!(error.code().as_u32(), 4001);
        assert!(
            error
                .to_string()
                .contains("expected 65 (mouth-v1) or 61 (legacy)"),
            "{error}"
        );
    }

    #[test]
    fn an_unreadable_path_is_a_model_error() {
        let error = inspect(Path::new("/nonexistent/policy.onnx")).unwrap_err();
        assert_eq!(error.code().as_u32(), 4001);
        assert!(error.to_string().contains("reading"), "{error}");
    }
}

#[tauri::command]
pub async fn viewer_start(
    app: AppHandle,
    state: State<'_, ViewerState>,
    request: ViewerRequest,
) -> Result<ViewerFacts, CommandError> {
    let state = state.inner().clone();
    let sink: FrameSink = Arc::new(move |payload| {
        let _ = app.emit(FRAME_EVENT, payload);
    });
    blocking(move || state.start(request, sink)).await
}

#[tauri::command]
pub async fn viewer_preview(
    state: State<'_, ViewerState>,
    request: ViewerRequest,
) -> Result<String, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.preview(request)).await
}

#[tauri::command]
pub async fn viewer_defaults() -> Result<ViewerDefaults, CommandError> {
    blocking(|| Ok(crate::viewer::defaults())).await
}

#[tauri::command]
pub async fn viewer_stop(state: State<'_, ViewerState>) -> Result<(), CommandError> {
    let state = state.inner().clone();
    blocking(move || state.stop()).await
}

#[tauri::command]
pub async fn viewer_status(state: State<'_, ViewerState>) -> Result<ViewerStatus, CommandError> {
    let state = state.inner().clone();
    blocking(move || state.status()).await
}

#[tauri::command]
pub async fn viewer_camera(
    state: State<'_, ViewerState>,
    request: CameraInput,
) -> Result<(), CommandError> {
    let state = state.inner().clone();
    blocking(move || state.camera(request)).await
}

#[tauri::command]
pub async fn viewer_input(
    state: State<'_, ViewerState>,
    request: ViewerInput,
) -> Result<(), CommandError> {
    let state = state.inner().clone();
    blocking(move || state.input(request)).await
}

#[tauri::command]
pub async fn deployment_inspect(
    host: String,
    port: u16,
) -> Result<Vec<studio_robot::deployment::DeviceModel>, CommandError> {
    Ok(studio_robot::deployment::Console::connect(&host, port)
        .await?
        .models()
        .await?)
}

#[tauri::command]
pub async fn deployment_apply(
    state: State<'_, ModelState>,
    host: String,
    port: u16,
    slot: studio_core::domain::ModelSlot,
    model_id: Option<String>,
) -> Result<studio_robot::deployment::DeviceModel, CommandError> {
    let _download;
    let (path, hash) = if let Some(id) = model_id {
        let record = state
            .list(None)?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| Error::with_code(ErrorCode::ModelInvalid, "model record not found"))?;
        (state.path(&id)?, Some(record.sha256))
    } else {
        let (directory, path) =
            blocking(move || studio_runtime::library::download_official_policy(slot)).await?;
        _download = directory;
        (path.to_string_lossy().into_owned(), None)
    };
    let key = slot.console_id();
    Ok(studio_robot::deployment::Console::connect(&host, port)
        .await?
        .apply(key, Path::new(&path), hash.as_deref())
        .await?)
}

#[tauri::command]
pub async fn nearby_robots() -> Result<studio_robot::discovery::ScanReport, CommandError> {
    Ok(studio_robot::discovery::scan().await?)
}

#[tauri::command]
pub async fn robot_wifi(
    name: String,
    action: studio_robot::wifi::Action,
    ssid: String,
    password: String,
    pin: String,
    setup: String,
) -> Result<studio_robot::wifi::Report, CommandError> {
    Ok(studio_robot::wifi::run(name, action, ssid, password, pin, setup).await?)
}

fn gpu_client() -> studio_core::Result<studio_runtime::cloud::Client> {
    studio_runtime::cloud::Client::from_file(
        &crate::workspace::data_dir().join("sensecraft-gpu.json"),
    )
}
#[tauri::command]
pub async fn gpu_catalog() -> Result<studio_core::cloud::Catalog, CommandError> {
    blocking(|| gpu_client()?.catalog()).await
}
#[tauri::command]
pub async fn gpu_save_demonstration(
    recording: studio_core::cloud::Demonstration,
) -> Result<studio_core::cloud::DemonstrationId, CommandError> {
    blocking(move || gpu_client()?.save_demonstration(&recording)).await
}
#[tauri::command]
pub async fn gpu_plans() -> Result<Vec<studio_core::cloud::TeachingPlan>, CommandError> {
    blocking(|| gpu_client()?.plans()).await
}
#[tauri::command]
pub async fn gpu_resolve_plan(
    goal: String,
) -> Result<studio_core::cloud::TeachingPlan, CommandError> {
    blocking(move || gpu_client()?.resolve_plan(&goal)).await
}
#[tauri::command]
pub async fn gpu_save_plan(goal: String) -> Result<studio_core::cloud::TeachingPlan, CommandError> {
    blocking(move || gpu_client()?.save_plan(&goal)).await
}
#[tauri::command]
pub async fn gpu_jobs() -> Result<Vec<studio_core::cloud::Job>, CommandError> {
    blocking(|| gpu_client()?.jobs()).await
}
#[tauri::command]
pub async fn gpu_job(id: String) -> Result<studio_core::cloud::Job, CommandError> {
    blocking(move || gpu_client()?.job(&id)).await
}
#[tauri::command]
pub async fn gpu_submit(
    spec: studio_core::cloud::Submission,
) -> Result<studio_core::cloud::Job, CommandError> {
    blocking(move || gpu_client()?.submit(&spec)).await
}
#[tauri::command]
pub async fn gpu_cancel(id: String) -> Result<studio_core::cloud::Job, CommandError> {
    blocking(move || gpu_client()?.cancel(&id)).await
}
#[tauri::command]
pub async fn gpu_import(id: String, name: String) -> Result<ModelRecord, CommandError> {
    blocking(move || {
        gpu_client()?.import(
            &id,
            &name,
            &studio_runtime::Library::new(crate::workspace::models_dir()),
        )
    })
    .await
}
