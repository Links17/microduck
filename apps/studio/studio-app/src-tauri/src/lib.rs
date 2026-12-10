//! The Tauri shell for Microduck Studio.
//!
//! This crate owns the window, the command boundary and the one robot session.
//! The robot contract and the runtime layout stay in their adapters; nothing
//! here parses protocol lines or reaches the filesystem on the UI's behalf.

use tracing::info;

mod commands;
mod environment;
mod models;
mod profile;
mod recording;
mod session;
mod simulation;
mod training;
mod viewer;
mod workspace;

pub use environment::{EnvironmentFact, EnvironmentItem, EnvironmentRequest};
pub use models::ModelState;
pub use profile::{Profile, ProfileState};
pub use recording::{RecorderState, RecordingStarted, RecordingSummary};
pub use session::{
    ConnectRequest, FetchRequest, FetchSummary, IntentOutcome, IntentRequest, LoadOutcome,
    LoadPolicyRequest, PolicySummary, SessionFacts, SkillEdit, SkillSummary, SlotSummary,
    StudioState, TransportKind,
};
pub use simulation::{SimFacts, SimLogs, SimPhase, SimRequest, SimState, SimStatus};
pub use training::{
    JobView, TrainingPhase, TrainingRecord, TrainingRequest, TrainingState, TrainingStatus,
    TrainingView,
};
pub use viewer::{CameraInput, ViewerFacts, ViewerInput, ViewerRequest, ViewerState, ViewerStatus};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    info!(target: "studio_app", "starting Microduck Studio");

    tauri::Builder::default()
        .manage(StudioState::new())
        .manage(SimState::new())
        .manage(RecorderState::new())
        .manage(TrainingState::new())
        .manage(ModelState::new())
        .manage(std::sync::Arc::new(
            studio_runtime::export_runtime::Download::default(),
        ))
        .manage(ProfileState::new())
        .manage(ViewerState::new())
        .invoke_handler(tauri::generate_handler![
            commands::connect,
            commands::disconnect,
            commands::session,
            commands::robot_policies,
            commands::robot_skills,
            commands::robot_intent,
            commands::robot_set_skill,
            commands::robot_remove_skill,
            commands::robot_load_policy,
            commands::fetch_policy,
            commands::sim_start,
            commands::sim_stop,
            commands::sim_status,
            commands::viewer_start,
            commands::viewer_preview,
            commands::viewer_defaults,
            commands::viewer_stop,
            commands::viewer_status,
            commands::viewer_camera,
            commands::viewer_input,
            commands::inspect_model,
            commands::start_recording,
            commands::stop_recording,
            commands::training_connect,
            commands::training_tasks,
            commands::training_start,
            commands::training_stop,
            commands::training_status,
            commands::training_checkpoints,
            commands::training_history,
            commands::training_job,
            commands::models_list,
            commands::gpu_catalog,
            commands::gpu_plans,
            commands::gpu_resolve_plan,
            commands::gpu_save_plan,
            commands::gpu_jobs,
            commands::gpu_job,
            commands::gpu_cancel,
            commands::gpu_submit,
            commands::gpu_save_demonstration,
            commands::gpu_import,
            commands::simulation_model_bytes,
            commands::model_choose_file,
            commands::model_checkpoint_candidates,
            commands::export_runtime_folder,
            commands::export_runtime_install,
            commands::export_runtime_progress,
            commands::export_runtime_pause,
            commands::model_project_tasks,
            commands::model_import,
            commands::training_import_checkpoint,
            commands::model_rename,
            commands::model_set_slot,
            commands::model_delete,
            commands::model_path,
            commands::deployment_inspect,
            commands::nearby_robots,
            commands::robot_wifi,
            commands::deployment_apply,
            commands::models_resolve,
            commands::model_export,
            commands::model_publish,
            commands::environment_check,
            commands::profile_get,
            commands::profile_save,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Microduck Studio");
}
