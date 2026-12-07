//! The simulation twin's process state, owned by the Tauri shell.
//!
//! Paths are explicit: the training repository holds `duck-body` and the ONNX
//! Runtime, and the daemon binary and its params file belong to whoever built
//! them. Nothing here guesses a checkout layout; a missing path is reported
//! before a process is spawned.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use studio_core::{Error, ErrorCode, Result};
use studio_runtime::{LaunchSpec, Simulation, SimulationSpec, Status, SupervisorConfig};
use tracing::info;

/// Where to find the two halves and their configuration.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SimRequest {
    /// The training repository root: it contains `.venv` and `duck-body`.
    pub rl_root: String,
    /// The `robotd` binary to run.
    pub robotd: String,
    /// The `robotd` params file naming the policies.
    pub params: String,
    /// An optional scene name or path passed to `duck-body`.
    #[serde(default)]
    pub scene: Option<String>,
    /// An explicit `libonnxruntime`; discovered under the venv when absent.
    #[serde(default)]
    pub ort: Option<String>,
}

/// The addresses a running twin is reachable on.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SimFacts {
    pub body_port: u16,
    pub socket: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SimPhase {
    #[default]
    Stopped,
    Running,
    Failed,
}

impl From<Status> for SimPhase {
    fn from(status: Status) -> Self {
        match status {
            Status::Stopped => Self::Stopped,
            Status::Running => Self::Running,
            Status::Failed => Self::Failed,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SimLogs {
    pub body: Vec<String>,
    pub robot: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SimStatus {
    pub running: bool,
    pub body: SimPhase,
    pub robot: SimPhase,
    pub body_health: bool,
    pub robot_health: bool,
    pub facts: Option<SimFacts>,
    pub logs: SimLogs,
}

/// The one simulation this shell may run.
#[derive(Clone, Default)]
pub struct SimState {
    running: Arc<Mutex<Option<Simulation>>>,
}

impl SimState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Validate the paths, launch both halves and keep them for [`stop`](Self::stop).
    pub fn start(&self, request: SimRequest) -> Result<SimFacts> {
        let paths = SimPaths::resolve(request)?;
        let mut slot = self
            .running
            .lock()
            .map_err(|_| state_error("the simulation lock is poisoned"))?;
        if slot.is_some() {
            return Err(state_error("a simulation is already running"));
        }

        let body = body_spec(&paths);
        let socket = socket_path();
        let (robotd, params, ort) = (paths.robotd, paths.params, paths.ort);
        let mut simulation = Simulation::new(
            SimulationSpec {
                body,
                socket: socket.clone(),
                config: SupervisorConfig {
                    ready_timeout: std::time::Duration::from_secs(30),
                    ..SupervisorConfig::default()
                },
            },
            move |port, socket| {
                LaunchSpec::new(robotd)
                    .arg("--sim")
                    .arg(format!("127.0.0.1:{port}"))
                    .arg("--params")
                    .arg(params.to_string_lossy().into_owned())
                    .arg("--socket")
                    .arg(socket.to_string_lossy())
                    .env("ORT_DYLIB_PATH", ort.to_string_lossy().into_owned())
            },
        )?;
        let facts = simulation.start()?;
        info!(
            body_port = facts.body_port,
            socket = %facts.socket.display(),
            "simulation twin is up"
        );
        *slot = Some(simulation);
        Ok(SimFacts {
            body_port: facts.body_port,
            socket: facts.socket.to_string_lossy().into_owned(),
        })
    }

    pub fn stop(&self) -> Result<()> {
        let mut slot = self
            .running
            .lock()
            .map_err(|_| state_error("the simulation lock is poisoned"))?;
        let Some(mut simulation) = slot.take() else {
            return Ok(());
        };
        let facts = simulation.facts();
        let result = simulation.stop();
        let _ = std::fs::remove_file(&facts.socket);
        result
    }

    pub fn status(&self) -> Result<SimStatus> {
        let mut slot = self
            .running
            .lock()
            .map_err(|_| state_error("the simulation lock is poisoned"))?;
        let Some(simulation) = slot.as_mut() else {
            return Ok(SimStatus::default());
        };
        let status = simulation.poll()?;
        let facts = simulation.facts();
        let logs = simulation.logs();
        Ok(SimStatus {
            running: true,
            body: status.body.into(),
            robot: status.robot.into(),
            body_health: simulation.body_health(),
            robot_health: simulation.robot_health(),
            facts: Some(SimFacts {
                body_port: facts.body_port,
                socket: facts.socket.to_string_lossy().into_owned(),
            }),
            logs: SimLogs {
                body: logs.body,
                robot: logs.robot,
            },
        })
    }

    /// The socket the running twin's daemon exposes, if it is running.
    pub fn socket(&self) -> Result<Option<String>> {
        let slot = self
            .running
            .lock()
            .map_err(|_| state_error("the simulation lock is poisoned"))?;
        Ok(slot
            .as_ref()
            .map(|simulation| simulation.facts().socket.to_string_lossy().into_owned()))
    }
}

#[derive(Debug)]
struct SimPaths {
    duck_body: PathBuf,
    robotd: PathBuf,
    params: PathBuf,
    ort: PathBuf,
    scene: Option<String>,
}

impl SimPaths {
    fn resolve(request: SimRequest) -> Result<Self> {
        let rl_root = directory(&request.rl_root, "training repository")?;
        let duck_body = rl_root.join(".venv/bin/duck-body");
        require_file(&duck_body, "duck-body")?;
        let robotd = existing(&request.robotd, "robotd")?;
        let params = existing(&request.params, "robotd params")?;
        let ort = match request
            .ort
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(path) => existing(path, "ONNX Runtime")?,
            None => find_onnx_runtime(&rl_root).ok_or_else(|| {
                launch_error(format!(
                    "no ONNX Runtime under {}; set the library path explicitly",
                    rl_root.join(".venv").display()
                ))
            })?,
        };
        Ok(Self {
            duck_body,
            robotd,
            params,
            ort,
            scene: request
                .scene
                .map(|scene| scene.trim().to_owned())
                .filter(|scene| !scene.is_empty()),
        })
    }
}

fn body_spec(paths: &SimPaths) -> LaunchSpec {
    let mut spec = LaunchSpec::new(&paths.duck_body)
        .arg("--ducks")
        .arg("1")
        .arg("--port")
        .arg("{port}")
        .arg("--keyframe")
        .arg("SIT");
    if let Some(scene) = &paths.scene {
        spec = spec.arg("--scene").arg(scene);
    }
    spec
}

fn existing(value: &str, what: &str) -> Result<PathBuf> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(launch_error(format!("a path to {what} is required")));
    }
    let path = PathBuf::from(trimmed);
    require_file(&path, what)?;
    Ok(path)
}

fn directory(value: &str, what: &str) -> Result<PathBuf> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(launch_error(format!("a path to {what} is required")));
    }
    let path = PathBuf::from(trimmed);
    if path.is_dir() {
        Ok(path)
    } else {
        Err(launch_error(format!(
            "{what} is not a directory: {}",
            path.display()
        )))
    }
}

fn require_file(path: &Path, what: &str) -> Result<()> {
    if path.is_file() {
        Ok(())
    } else {
        Err(launch_error(format!(
            "{what} is not a file: {}",
            path.display()
        )))
    }
}

/// The wheel's runtime sits under the venv's platform directory, and its name
/// depends on the platform: `.so.<version>`, `.dylib`, or a plain `.so`.
pub(crate) fn find_onnx_runtime(root: &Path) -> Option<PathBuf> {
    let lib = root.join(".venv/lib");
    for entry in std::fs::read_dir(lib).ok()?.flatten() {
        let capi = entry.path().join("site-packages/onnxruntime/capi");
        let Ok(files) = std::fs::read_dir(capi) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            if name.starts_with("libonnxruntime")
                && (name.contains(".so") || name.ends_with(".dylib"))
            {
                return Some(file.path());
            }
        }
    }
    None
}

/// Short enough for a Unix socket even under a long temporary directory.
fn socket_path() -> PathBuf {
    std::env::temp_dir().join(format!("microduck-studio-{}.sock", std::process::id()))
}

fn launch_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::RuntimeLaunch, message.into())
}

fn state_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::WorkspaceState, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, body: &str) {
        std::fs::write(path, body).unwrap();
    }

    fn request(root: &Path, robotd: &Path, params: &Path, ort: &Path) -> SimRequest {
        SimRequest {
            rl_root: root.to_string_lossy().into_owned(),
            robotd: robotd.to_string_lossy().into_owned(),
            params: params.to_string_lossy().into_owned(),
            scene: None,
            ort: Some(ort.to_string_lossy().into_owned()),
        }
    }

    #[test]
    fn a_missing_requirement_is_named_before_anything_is_spawned() {
        let directory = tempfile::tempdir().unwrap();
        let error = SimPaths::resolve(SimRequest {
            rl_root: directory.path().to_string_lossy().into_owned(),
            robotd: "/nonexistent/robotd".to_owned(),
            params: "/nonexistent/robotd.toml".to_owned(),
            scene: None,
            ort: None,
        })
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::RuntimeLaunch);
        assert!(error.to_string().contains("duck-body"), "{error}");
    }

    #[test]
    fn the_runtime_is_discovered_under_the_venv() {
        let directory = tempfile::tempdir().unwrap();
        let capi = directory
            .path()
            .join(".venv/lib/python3.12/site-packages/onnxruntime/capi");
        std::fs::create_dir_all(&capi).unwrap();
        write(&capi.join("libonnxruntime.so.1.24"), "");
        let found = find_onnx_runtime(directory.path()).unwrap();
        assert!(found.ends_with("libonnxruntime.so.1.24"));

        std::fs::remove_file(&found).unwrap();
        write(&capi.join("libonnxruntime.1.24.dylib"), "");
        let found = find_onnx_runtime(directory.path()).unwrap();
        assert!(found.ends_with("libonnxruntime.1.24.dylib"));
    }

    #[test]
    fn the_socket_path_stays_short() {
        let path = socket_path();
        assert!(path.to_string_lossy().len() < 100);
    }

    #[test]
    fn resolved_paths_and_a_scene_make_the_body_arguments() {
        let directory = tempfile::tempdir().unwrap();
        let bin = directory.path().join(".venv/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let duck = bin.join("duck-body");
        write(&duck, "");
        let robotd = directory.path().join("robotd");
        write(&robotd, "");
        let params = directory.path().join("robotd.toml");
        write(&params, "");
        let ort = directory.path().join("libonnxruntime.dylib");
        write(&ort, "");
        let mut request = request(directory.path(), &robotd, &params, &ort);
        request.scene = Some(" apartment ".to_owned());

        let paths = SimPaths::resolve(request).unwrap();
        let spec = body_spec(&paths);
        assert_eq!(spec.program, duck);
        assert_eq!(
            spec.args,
            [
                "--ducks",
                "1",
                "--port",
                "{port}",
                "--keyframe",
                "SIT",
                "--scene",
                "apartment"
            ]
        );
    }
}
