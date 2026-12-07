//! Readiness checks for the pieces the simulation and training commands need.
//!
//! The studio does not install Python itself yet; a person points it at a
//! `microduck_rl` checkout. This check says which of those paths exist before a
//! start fails, which is the difference between "the body did not start" and
//! "there is no `duck-body` in that checkout".

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use studio_core::{Error, ErrorCode, Result};

use crate::simulation::find_onnx_runtime;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentRequest {
    pub rl_root: String,
    pub robotd: String,
    pub params: String,
    #[serde(default)]
    pub ort: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentItem {
    Repository,
    Virtualenv,
    DuckBody,
    Robotd,
    Params,
    OnnxRuntime,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentFact {
    pub item: EnvironmentItem,
    pub path: String,
    pub ok: bool,
}

pub fn check(request: &EnvironmentRequest) -> Result<Vec<EnvironmentFact>> {
    let root = request.rl_root.trim();
    if root.is_empty() {
        return Err(Error::with_code(
            ErrorCode::WorkspaceRequest,
            "a training repository is required",
        ));
    }
    let root = Path::new(root);
    let venv = root.join(".venv");
    let duck_body = venv.join("bin/duck-body");
    let robotd = PathBuf::from(request.robotd.trim());
    let params = PathBuf::from(request.params.trim());
    let ort = request
        .ort
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| find_onnx_runtime(root));

    Ok(vec![
        fact(EnvironmentItem::Repository, root.to_path_buf(), is_dir),
        fact(EnvironmentItem::Virtualenv, venv, is_dir),
        fact(EnvironmentItem::DuckBody, duck_body, is_executable),
        fact(EnvironmentItem::Robotd, robotd, is_executable),
        fact(EnvironmentItem::Params, params, is_file),
        fact(
            EnvironmentItem::OnnxRuntime,
            ort.unwrap_or_default(),
            is_file,
        ),
    ])
}

fn fact(item: EnvironmentItem, path: PathBuf, check: impl Fn(&Path) -> bool) -> EnvironmentFact {
    let ok = check(&path);
    EnvironmentFact {
        item,
        path: path.to_string_lossy().into_owned(),
        ok,
    }
}

fn is_dir(path: &Path) -> bool {
    path.is_dir()
}

fn is_file(path: &Path) -> bool {
    path.is_file()
}

fn is_executable(path: &Path) -> bool {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return false,
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn every_missing_piece_is_reported_without_failing() {
        let directory = tempfile::tempdir().unwrap();
        let facts = check(&EnvironmentRequest {
            rl_root: directory
                .path()
                .join("absent")
                .to_string_lossy()
                .into_owned(),
            robotd: directory
                .path()
                .join("robotd")
                .to_string_lossy()
                .into_owned(),
            params: directory
                .path()
                .join("robotd.toml")
                .to_string_lossy()
                .into_owned(),
            ort: None,
        })
        .unwrap();
        assert_eq!(facts.len(), 6);
        assert!(facts.iter().all(|fact| !fact.ok));
        assert_eq!(facts[0].item, EnvironmentItem::Repository);
    }

    #[cfg(unix)]
    #[test]
    fn a_checkout_reports_what_is_ready() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::create_dir_all(root.join(".venv/bin")).unwrap();
        executable(&root.join(".venv/bin/duck-body"));
        executable(&root.join("robotd"));
        std::fs::write(root.join("params.toml"), b"x").unwrap();
        let facts = check(&EnvironmentRequest {
            rl_root: root.to_string_lossy().into_owned(),
            robotd: root.join("robotd").to_string_lossy().into_owned(),
            params: root.join("params.toml").to_string_lossy().into_owned(),
            ort: None,
        })
        .unwrap();
        let ok: Vec<(EnvironmentItem, bool)> =
            facts.into_iter().map(|fact| (fact.item, fact.ok)).collect();
        assert_eq!(
            ok,
            [
                (EnvironmentItem::Repository, true),
                (EnvironmentItem::Virtualenv, true),
                (EnvironmentItem::DuckBody, true),
                (EnvironmentItem::Robotd, true),
                (EnvironmentItem::Params, true),
                (EnvironmentItem::OnnxRuntime, false),
            ]
        );
    }

    #[test]
    fn a_blank_repository_is_a_request_error() {
        let error = check(&EnvironmentRequest {
            rl_root: "  ".to_owned(),
            robotd: "robotd".to_owned(),
            params: "params.toml".to_owned(),
            ort: None,
        })
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::WorkspaceRequest);
    }
}
