//! The local profile shown in the title bar.
//!
//! WonderRL's accounts are a Hiwonder cloud feature the studio does not join;
//! what remains is a name kept on this machine, so the workbench can greet the
//! person using it. Nothing is sent anywhere.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use studio_core::{Error, ErrorCode, Result};

use crate::workspace;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Profile {
    pub name: String,
}

/// The one profile file this shell reads and writes.
#[derive(Clone)]
pub struct ProfileState {
    path: PathBuf,
}

impl ProfileState {
    pub fn new() -> Self {
        Self {
            path: workspace::data_dir().join("profile.json"),
        }
    }

    #[cfg(test)]
    pub fn with_path(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn get(&self) -> Result<Profile> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Profile::default());
            }
            Err(error) => return Err(state_error(&self.path, error)),
        };
        serde_json::from_slice(&bytes).map_err(|error| {
            Error::with_code(
                ErrorCode::WorkspaceState,
                format!("parsing {}: {error}", self.path.display()),
            )
        })
    }

    /// A name is optional: an empty one clears the profile back to a guest.
    pub fn save(&self, name: &str) -> Result<Profile> {
        let name = name.trim();
        if name.chars().count() > 64 {
            return Err(request_error("a profile name is at most 64 characters"));
        }
        if name.chars().any(char::is_control) {
            return Err(request_error(
                "a profile name cannot contain control characters",
            ));
        }
        let profile = Profile {
            name: name.to_owned(),
        };
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| state_error(parent, error))?;
        }
        let temporary = self.path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(&profile)
            .map_err(|error| Error::with_code(ErrorCode::WorkspaceState, error.to_string()))?;
        std::fs::write(&temporary, bytes).map_err(|error| state_error(&temporary, error))?;
        std::fs::rename(&temporary, &self.path).map_err(|error| state_error(&self.path, error))?;
        Ok(profile)
    }
}

impl Default for ProfileState {
    fn default() -> Self {
        Self::new()
    }
}

fn state_error(path: &Path, error: std::io::Error) -> Error {
    Error::with_code(
        ErrorCode::WorkspaceState,
        format!("profile {}: {error}", path.display()),
    )
}

fn request_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::WorkspaceRequest, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_profile_is_an_empty_guest() {
        let directory = tempfile::tempdir().unwrap();
        let state = ProfileState::with_path(directory.path().join("profile.json"));
        assert_eq!(state.get().unwrap(), Profile::default());
    }

    #[test]
    fn a_saved_profile_survives_a_new_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("profile.json");
        let saved = ProfileState::with_path(path.clone())
            .save("  Lin  ")
            .unwrap();
        assert_eq!(saved.name, "Lin");
        assert_eq!(ProfileState::with_path(path).get().unwrap().name, "Lin");
    }

    #[test]
    fn a_long_or_control_name_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let state = ProfileState::with_path(directory.path().join("profile.json"));
        assert_eq!(
            state.save(&"a".repeat(65)).unwrap_err().code(),
            ErrorCode::WorkspaceRequest
        );
        assert_eq!(
            state.save("bad\nname").unwrap_err().code(),
            ErrorCode::WorkspaceRequest
        );
        assert_eq!(state.save("   ").unwrap().name, "");
    }
}
