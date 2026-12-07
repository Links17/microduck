//! The Tauri shell for Microduck Studio.
//!
//! This crate owns the window, the command boundary and the one robot session.
//! The robot contract and the runtime layout stay in their adapters; nothing
//! here parses protocol lines or reaches the filesystem on the UI's behalf.

use tracing::info;

mod commands;
mod recording;
mod session;
mod simulation;
mod training;

pub use recording::{RecorderState, RecordingStarted, RecordingSummary};
pub use session::{
    ConnectRequest, FetchRequest, FetchSummary, IntentOutcome, IntentRequest, PolicySummary,
    SessionFacts, SkillEdit, SkillSummary, SlotSummary, StudioState, TransportKind,
};
pub use simulation::{SimFacts, SimLogs, SimPhase, SimRequest, SimState, SimStatus};
pub use training::{
    JobView, TrainingPhase, TrainingRecord, TrainingRequest, TrainingState, TrainingStatus,
    TrainingView,
};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    info!(target: "studio_app", "starting Microduck Studio");

    tauri::Builder::default()
        .manage(StudioState::new())
        .manage(SimState::new())
        .manage(RecorderState::new())
        .manage(TrainingState::new())
        .invoke_handler(tauri::generate_handler![
            commands::connect,
            commands::disconnect,
            commands::session,
            commands::robot_policies,
            commands::robot_skills,
            commands::robot_intent,
            commands::robot_set_skill,
            commands::robot_remove_skill,
            commands::fetch_policy,
            commands::sim_start,
            commands::sim_stop,
            commands::sim_status,
            commands::inspect_model,
            commands::start_recording,
            commands::stop_recording,
            commands::training_tasks,
            commands::training_start,
            commands::training_stop,
            commands::training_status,
            commands::training_checkpoints,
            commands::training_history,
            commands::training_job,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Microduck Studio");
}
