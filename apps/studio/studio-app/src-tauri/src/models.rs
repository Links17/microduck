//! The model library, owned by the shell.
//!
//! The runtime crate owns the files, hashing, ONNX gate, export and publish
//! commands; this module owns where the library lives and the smaller rules
//! about paths the UI may ask about.

use std::path::PathBuf;

use serde::Serialize;
use studio_core::{Error, ErrorCode, Result};
use studio_runtime::{ExportRequest, Library, ModelKind, ModelRecord, PublishRequest};

use crate::workspace;

/// Where a model id points, as a simulation slot needs it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedModel {
    pub path: String,
    pub kind: ModelKind,
    pub task: Option<String>,
}

/// The one model library this shell reads and writes.
#[derive(Clone)]
pub struct ModelState {
    library: Library,
}

impl ModelState {
    pub fn new() -> Self {
        Self {
            library: Library::new(workspace::models_dir()),
        }
    }

    #[cfg(test)]
    pub fn with_root(root: PathBuf) -> Self {
        Self {
            library: Library::new(root),
        }
    }

    pub fn list(&self, query: Option<String>) -> Result<Vec<ModelRecord>> {
        match query {
            Some(query) => self.library.list_matching(&query),
            None => self.library.list(),
        }
    }

    /// Import a file the user picked. The path must be absolute: the shell's
    /// working directory is not the user's, and a relative path would name a
    /// file they did not choose.
    #[cfg(test)]
    pub fn import(&self, path: &str) -> Result<ModelRecord> {
        self.import_named(path, None, None)
    }

    pub fn import_named(
        &self,
        path: &str,
        name: Option<&str>,
        slot: Option<studio_core::domain::ModelSlot>,
    ) -> Result<ModelRecord> {
        let path = path.trim();
        if path.is_empty() {
            return Err(request_error("a model path is required"));
        }
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err(request_error("a model path must be absolute"));
        }
        self.library.import_named(&path, name, slot)
    }

    pub fn import_checkpoint(
        &self,
        checkpoint: &studio_runtime::training::TrainingCheckpoint,
        task: String,
    ) -> Result<ModelRecord> {
        self.library.import_as(
            &checkpoint.path,
            studio_runtime::ModelOrigin::Imported,
            Some(checkpoint.source.clone()),
            Some(task),
        )
    }

    pub fn set_slot(&self, id: &str, slot: studio_core::domain::ModelSlot) -> Result<ModelRecord> {
        self.library.set_slot(id, slot)
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<ModelRecord> {
        self.library.rename(id, name)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        self.library.delete(id)
    }

    /// The stored file's absolute path, for loading it into a local duck.
    pub fn path(&self, id: &str) -> Result<String> {
        let record = self.library.get(id)?;
        Ok(self.library.path(&record).to_string_lossy().into_owned())
    }

    /// The file behind a model id plus what a simulation slot needs to know.
    pub fn resolve(&self, id: &str) -> Result<ResolvedModel> {
        let record = self.library.get(id)?;
        Ok(ResolvedModel {
            path: self.library.path(&record).to_string_lossy().into_owned(),
            kind: record.kind,
            task: record.task,
        })
    }

    pub fn export(&self, request: &ExportRequest) -> Result<ModelRecord> {
        self.library.export(request)
    }

    pub fn publish(&self, request: &PublishRequest) -> Result<ModelRecord> {
        self.library.publish(request)
    }
}

impl Default for ModelState {
    fn default() -> Self {
        Self::new()
    }
}

fn request_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::WorkspaceRequest, message.into())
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
    fn import_refuses_relative_and_blank_paths() {
        let directory = tempfile::tempdir().unwrap();
        let state = ModelState::with_root(directory.path().to_path_buf());
        for path in ["", "   ", "model.onnx"] {
            assert_eq!(
                state.import(path).unwrap_err().code(),
                ErrorCode::WorkspaceRequest
            );
        }
    }

    #[test]
    fn a_registered_checkpoint_resolves_after_restart_and_survives_removal() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("walk.pt");
        std::fs::write(&file, b"checkpoint fixture").unwrap();
        let root = directory.path().join("models");
        let state = ModelState::with_root(root.clone());
        let record = state.import(&file.to_string_lossy()).unwrap();
        assert_eq!(record.name, "walk.pt");
        assert!(state.import(&file.to_string_lossy()).is_err());
        let reopened = ModelState::with_root(root);
        assert_eq!(reopened.list(None).unwrap().len(), 1);
        let resolved = reopened.resolve(&record.id).unwrap();
        assert_eq!(resolved.kind, ModelKind::Checkpoint);
        assert_eq!(PathBuf::from(resolved.path), file.canonicalize().unwrap());
        reopened.delete(&record.id).unwrap();
        assert!(reopened.list(None).unwrap().is_empty());
        assert_eq!(std::fs::read(file).unwrap(), b"checkpoint fixture");
    }

    #[test]
    fn import_list_search_rename_and_delete() {
        let directory = tempfile::tempdir().unwrap();
        let state = ModelState::with_root(directory.path().join("models"));
        let record = state
            .import(&fixture("feedforward.onnx").to_string_lossy())
            .unwrap();
        assert_eq!(record.contract.unwrap().observation, 61);
        assert_eq!(state.list(None).unwrap().len(), 1);
        assert_eq!(state.list(Some("feed".to_owned())).unwrap().len(), 1);
        assert_eq!(state.list(Some("walk".to_owned())).unwrap().len(), 0);
        let renamed = state.rename(&record.id, "walk v1").unwrap();
        assert_eq!(renamed.name, "walk v1");
        state.delete(&record.id).unwrap();
        assert!(state.list(None).unwrap().is_empty());
    }
}
