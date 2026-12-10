//! Where the shell keeps its own files: training history and the model library.
//!
//! macOS app data lives under `~/Library/Application Support`; other platforms
//! follow XDG. The app is only bundled for macOS today, but the fallback keeps
//! a Linux development build from writing somewhere surprising.

use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    #[cfg(target_os = "macos")]
    let base = home.join("Library/Application Support/Microduck Studio");
    #[cfg(not(target_os = "macos"))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"))
        .join("microduck-studio");
    base
}

pub fn export_runtime_folder() -> PathBuf {
    std::fs::read(data_dir().join("export-location.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| data_dir().join("runtimes"))
}

pub fn training_dir() -> PathBuf {
    data_dir().join("training")
}

pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}
