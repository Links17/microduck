//! The Tauri shell for Microduck Studio.
//!
//! This crate owns the window, the command boundary and the one robot session.
//! The robot contract and the runtime layout stay in their adapters; nothing
//! here parses protocol lines or reaches the filesystem on the UI's behalf.

use tracing::info;

mod commands;
mod session;

pub use session::{
    ConnectRequest, FetchRequest, FetchSummary, IntentOutcome, IntentRequest, PolicySummary,
    SessionFacts, SkillSummary, SlotSummary, StudioState, TransportKind,
};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    info!(target: "studio_app", "starting Microduck Studio");

    tauri::Builder::default()
        .manage(StudioState::new())
        .invoke_handler(tauri::generate_handler![
            commands::connect,
            commands::disconnect,
            commands::session,
            commands::robot_policies,
            commands::robot_skills,
            commands::robot_intent,
            commands::fetch_policy,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Microduck Studio");
}
