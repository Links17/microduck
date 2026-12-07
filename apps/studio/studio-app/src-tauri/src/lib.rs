//! The Tauri shell for Microduck Studio.
//!
//! This crate owns the window and, later, the command boundary and app state.
//! The robot contract and the runtime layout stay in their adapters; nothing
//! here parses protocol lines or reaches the filesystem on the UI's behalf.

use tracing::info;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    info!(target: "studio_app", "starting Microduck Studio");

    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running Microduck Studio");
}
