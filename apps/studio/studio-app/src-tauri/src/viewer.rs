//! The policy simulation viewer.
//!
//! `infer_policy.py` normally opens a MuJoCo desktop window. The studio runs it
//! through [`scripts/studio_viewer.py`], which swaps that window for an
//! offscreen renderer and streams RGBA frames over a loopback socket. This
//! module owns the process, the frame half of that socket, the camera input and
//! the JSON commands the UI sends.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use studio_core::{Error, ErrorCode, Result};
use tracing::{info, warn};

use crate::workspace;

/// The event the UI listens on for each rendered frame.
pub const FRAME_EVENT: &str = "sim-frame";

const VIEWER_SCRIPT: &str = include_str!("../resources/studio_viewer.py");
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_FRAME_SIDE: u32 = 4096;
const LOG_LINES: usize = 400;

/// One policy slot: an ONNX file, or a `.pt` checkpoint with the task that
/// produced it (exported to ONNX before the viewer starts).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ViewerSlot {
    pub path: String,
    #[serde(default)]
    pub task: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ViewerSlots {
    #[serde(default)]
    pub walking: Option<ViewerSlot>,
    #[serde(default)]
    pub standing: Option<ViewerSlot>,
    #[serde(default)]
    pub sitstand: Option<ViewerSlot>,
    #[serde(default)]
    pub ground_pick: Option<ViewerSlot>,
    #[serde(default)]
    pub kick_left: Option<ViewerSlot>,
    #[serde(default)]
    pub kick_right: Option<ViewerSlot>,
}

/// Official policies and a runtime project found in a local WonderRL
/// installation, in the six slot order the UI uses.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ViewerDefaults {
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub models: Vec<Option<String>>,
    /// The runtime's inference scene: the room the official app shows, not the
    /// bare training plane `infer_policy.py` falls back to.
    #[serde(default)]
    pub scene: Option<String>,
}

const OFFICIAL_MODELS: [&str; 6] = [
    "walk/velocity.onnx",
    "stand/stand.onnx",
    "sitstand/sitstand.onnx",
    "groundpick/ground_pick.onnx",
    "kickL/ball_kick_left.onnx",
    "kickR/ball_kick_right.onnx",
];

const INFERENCE_SCENE: &str =
    "src/mjlab_microduck/wonderduck/robot/wonderduck/mujoco/scene_visual.xml";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ViewerRequest {
    pub rl_root: String,
    #[serde(default)]
    pub slots: ViewerSlots,
    #[serde(default)]
    pub scene: Option<String>,
    #[serde(default)]
    pub save_csv: Option<String>,
    #[serde(default)]
    pub record_seconds: Option<u64>,
    #[serde(default)]
    pub colorway: Option<String>,
    #[serde(default)]
    pub lin_vel_x: Option<f64>,
    #[serde(default)]
    pub lin_vel_y: Option<f64>,
    #[serde(default)]
    pub ang_vel_z: Option<f64>,
    #[serde(default)]
    pub new_cmd_obs: bool,
    #[serde(default)]
    pub no_bam: bool,
    /// A Python interpreter; the repository's `.venv/bin/python` is the default.
    #[serde(default)]
    pub python: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ViewerFacts {
    pub pid: u32,
    pub width: u32,
    pub height: u32,
    pub command: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CameraInput {
    pub orbit_x: f64,
    pub orbit_y: f64,
    pub pan_x: f64,
    pub pan_y: f64,
    pub zoom: f64,
    pub reset: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ViewerInput {
    pub command: String,
    #[serde(default)]
    pub args: Vec<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FramePayload {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub time: f64,
    /// JPEG bytes, base64 encoded.
    pub jpeg: String,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ViewerStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub time: f64,
    pub logs: Vec<String>,
    pub error: Option<String>,
}

pub type FrameSink = Arc<dyn Fn(FramePayload) + Send + Sync>;

#[derive(Clone, Default)]
pub struct ViewerState {
    running: Arc<Mutex<Option<Arc<Viewer>>>>,
}

struct Viewer {
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    logs: Arc<Mutex<VecDeque<String>>>,
    camera: Arc<Mutex<CameraInput>>,
    stop: Arc<AtomicBool>,
    seq: Arc<AtomicU64>,
    time: Arc<Mutex<f64>>,
    error: Mutex<Option<String>>,
    facts: ViewerFacts,
}

#[derive(Debug)]
struct Spec {
    python: PathBuf,
    infer: PathBuf,
    root: PathBuf,
    args: Vec<String>,
    colorway: Option<String>,
    command: String,
}

impl ViewerState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&self, request: ViewerRequest, sink: FrameSink) -> Result<ViewerFacts> {
        {
            let mut slot = self
                .running
                .lock()
                .map_err(|_| state_error("the viewer lock is poisoned"))?;
            if let Some(viewer) = slot.as_ref() {
                if viewer.is_alive() {
                    return Err(state_error("a simulation viewer is already running"));
                }
                *slot = None;
            }
        }
        let spec = Spec::validate(&request)?;
        let script = viewer_script()?;
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|error| launch_error(format!("binding the frame port: {error}")))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| launch_error(format!("configuring the frame port: {error}")))?;
        let port = listener
            .local_addr()
            .map_err(|error| launch_error(format!("reading the frame port: {error}")))?
            .port();

        let mut command = Command::new(&spec.python);
        command
            .arg(&script)
            .arg(port.to_string())
            .arg(request.record_seconds.unwrap_or(0).to_string());
        if let Some(colorway) = &spec.colorway {
            command.arg(format!("--colorway={colorway}"));
        }
        command
            .arg(&spec.infer)
            .args(&spec.args)
            .current_dir(&spec.root)
            .env("PYTHONUNBUFFERED", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        info!(python = %spec.python.display(), "starting the policy viewer");
        let mut child = command.spawn().map_err(|error| {
            launch_error(format!("starting {}: {error}", spec.python.display()))
        })?;
        let stdin = match child.stdin.take() {
            Some(stdin) => stdin,
            None => {
                let _ = child.kill();
                return Err(launch_error("the viewer process has no stdin"));
            }
        };
        let pid = child.id();
        let logs = Arc::new(Mutex::new(VecDeque::with_capacity(LOG_LINES)));
        let facts = ViewerFacts {
            pid,
            width: 960,
            height: 540,
            command: spec.command.clone(),
        };
        let viewer = Arc::new(Viewer {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            logs: Arc::clone(&logs),
            camera: Arc::new(Mutex::new(CameraInput::default())),
            stop: Arc::new(AtomicBool::new(false)),
            seq: Arc::new(AtomicU64::new(0)),
            time: Arc::new(Mutex::new(0.0)),
            error: Mutex::new(None),
            facts: facts.clone(),
        });

        {
            let mut slot = self
                .running
                .lock()
                .map_err(|_| state_error("the viewer lock is poisoned"))?;
            *slot = Some(Arc::clone(&viewer));
        }

        spawn_output(viewer.clone(), true);
        spawn_output(viewer.clone(), false);
        spawn_frames(viewer, listener, sink);
        Ok(facts)
    }

    /// The command a start with this request would run, without starting it.
    pub fn preview(&self, request: ViewerRequest) -> Result<String> {
        Ok(Spec::validate(&request)?.command)
    }

    pub fn stop(&self) -> Result<()> {
        let viewer = {
            let mut slot = self
                .running
                .lock()
                .map_err(|_| state_error("the viewer lock is poisoned"))?;
            slot.take()
        };
        if let Some(viewer) = viewer {
            viewer.stop();
        }
        Ok(())
    }

    pub fn status(&self) -> Result<ViewerStatus> {
        let viewer = self
            .running
            .lock()
            .map_err(|_| state_error("the viewer lock is poisoned"))?
            .clone();
        Ok(match viewer {
            Some(viewer) => viewer.status(),
            None => ViewerStatus {
                running: false,
                pid: None,
                time: 0.0,
                logs: Vec::new(),
                error: None,
            },
        })
    }

    pub fn camera(&self, input: CameraInput) -> Result<()> {
        let viewer = self.current()?;
        let mut camera = viewer
            .camera
            .lock()
            .map_err(|_| state_error("the camera lock is poisoned"))?;
        camera.orbit_x += input.orbit_x;
        camera.orbit_y += input.orbit_y;
        camera.pan_x += input.pan_x;
        camera.pan_y += input.pan_y;
        camera.zoom += input.zoom;
        camera.reset |= input.reset;
        Ok(())
    }

    pub fn input(&self, input: ViewerInput) -> Result<()> {
        let line = command_line(&input)?;
        let viewer = self.current()?;
        let mut stdin = viewer
            .stdin
            .lock()
            .map_err(|_| state_error("the viewer stdin lock is poisoned"))?;
        writeln!(stdin, "{line}")
            .and_then(|_| stdin.flush())
            .map_err(|error| launch_error(format!("sending a simulation command: {error}")))
    }

    fn current(&self) -> Result<Arc<Viewer>> {
        self.running
            .lock()
            .map_err(|_| state_error("the viewer lock is poisoned"))?
            .clone()
            .ok_or_else(|| state_error("no simulation viewer is running"))
    }
}

impl Viewer {
    fn is_alive(&self) -> bool {
        self.child
            .lock()
            .map(|mut child| matches!(child.try_wait(), Ok(None)))
            .unwrap_or(false)
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut stdin) = self.stdin.lock() {
            let _ = writeln!(stdin, "[\"key\",\"q\"]");
            let _ = stdin.flush();
        }
        let mut child = match self.child.lock() {
            Ok(child) => child,
            Err(_) => return,
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                _ => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    fn status(&self) -> ViewerStatus {
        let mut running = false;
        let mut failure = None;
        if let Ok(mut child) = self.child.lock() {
            match child.try_wait() {
                Ok(None) => running = true,
                Ok(Some(status)) => {
                    if !self.stop.load(Ordering::SeqCst) {
                        failure = Some(format!("the simulation exited ({status})"));
                    }
                }
                Err(error) => failure = Some(format!("reading the viewer process: {error}")),
            }
        }
        let logs = self
            .logs
            .lock()
            .map(|logs| logs.iter().cloned().collect())
            .unwrap_or_default();
        let time = self.time.lock().map(|time| *time).unwrap_or(0.0);
        let stored = self.error.lock().ok().and_then(|error| error.clone());
        ViewerStatus {
            running,
            pid: Some(self.facts.pid),
            time,
            logs,
            error: stored.or(failure),
        }
    }
}

struct ResolvedModels {
    walking: Option<PathBuf>,
    standing: Option<PathBuf>,
    sitstand: Option<PathBuf>,
    ground_pick: Option<PathBuf>,
    kick_left: Option<PathBuf>,
    kick_right: Option<PathBuf>,
}

impl ResolvedModels {
    fn resolve(slots: &ViewerSlots, root: &Path, python: &Path, exports: &Path) -> Result<Self> {
        Ok(Self {
            walking: slot_model(slots.walking.as_ref(), root, python, exports)?,
            standing: slot_model(slots.standing.as_ref(), root, python, exports)?,
            sitstand: slot_model(slots.sitstand.as_ref(), root, python, exports)?,
            ground_pick: slot_model(slots.ground_pick.as_ref(), root, python, exports)?,
            kick_left: slot_model(slots.kick_left.as_ref(), root, python, exports)?,
            kick_right: slot_model(slots.kick_right.as_ref(), root, python, exports)?,
        })
    }
}

/// Discover the official policies and runtime project of a local WonderRL
/// installation. Nothing is copied; the paths are used as they are.
pub fn defaults() -> ViewerDefaults {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let mut found = discover(&home.join(".config/WonderRL"));
    if let Some(project) =
        studio_runtime::export_runtime::ready(&crate::workspace::export_runtime_folder())
    {
        let scene = project.join(INFERENCE_SCENE);
        found.scene = scene
            .is_file()
            .then(|| scene.to_string_lossy().into_owned());
        found.project = Some(project.to_string_lossy().into_owned());
    }
    found
}

fn discover(config: &Path) -> ViewerDefaults {
    let models = OFFICIAL_MODELS
        .iter()
        .map(|relative| {
            let path = config.join("official-models").join(relative);
            path.is_file().then(|| path.to_string_lossy().into_owned())
        })
        .collect();
    let project = newest_project(&config.join("runtimes"));
    let scene = project
        .as_deref()
        .map(|project| Path::new(project).join(INFERENCE_SCENE))
        .filter(|scene| scene.is_file())
        .map(|scene| scene.to_string_lossy().into_owned());
    ViewerDefaults {
        project,
        models,
        scene,
    }
}

fn newest_project(runtimes: &Path) -> Option<String> {
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(runtimes).ok()?.flatten() {
        let project = entry.path().join("project");
        if !project.join("scripts/infer_policy.py").is_file()
            || !project.join(".venv/bin/python").is_file()
        {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        if newest.as_ref().is_none_or(|(time, _)| modified > *time) {
            newest = Some((modified, project));
        }
    }
    newest.map(|(_, project)| project.to_string_lossy().into_owned())
}

fn auto_csv(root: &Path) -> Result<PathBuf> {
    let directory = root.join(".studio/exports");
    std::fs::create_dir_all(&directory)
        .map_err(|error| launch_error(format!("creating {}: {error}", directory.display())))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    Ok(directory.join(format!("sim-{stamp}.csv")))
}

fn slot_model(
    slot: Option<&ViewerSlot>,
    root: &Path,
    python: &Path,
    exports: &Path,
) -> Result<Option<PathBuf>> {
    let Some(slot) = slot else { return Ok(None) };
    let path = existing(&slot.path, "a slot model")?;
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("onnx") => Ok(Some(path)),
        Some("pt") => {
            export_checkpoint(root, python, &path, slot.task.as_deref(), exports).map(Some)
        }
        _ => Err(request_error(
            "a slot model must be a .onnx file or a .pt checkpoint",
        )),
    }
}

impl Spec {
    fn validate(request: &ViewerRequest) -> Result<Self> {
        let root = directory(&request.rl_root, "a training repository")?;
        let python = match request.python.as_deref().map(str::trim) {
            Some(path) if !path.is_empty() => existing(path, "a Python interpreter")?,
            _ => {
                let path = root.join(".venv/bin/python");
                require_file(&path, "python")?;
                path
            }
        };
        let infer = root.join("scripts/infer_policy.py");
        require_file(&infer, "infer_policy.py")?;
        let exports = workspace::data_dir().join("viewer/exports");
        let models = ResolvedModels::resolve(&request.slots, &root, &python, &exports)?;
        if models.walking.is_none() && models.standing.is_none() && models.sitstand.is_none() {
            return Err(request_error(
                "bind a walking, standing or sit-stand model before a start",
            ));
        }
        let scene = optional_file(request.scene.as_deref(), "a scene")?;
        if let Some(scene) = &scene
            && scene.extension().and_then(|ext| ext.to_str()) != Some("xml")
        {
            return Err(request_error("a custom scene must be an .xml file"));
        }
        let save_csv = match request.save_csv.as_deref().map(str::trim) {
            Some("auto") => Some(auto_csv(&root)?),
            Some(path) if !path.is_empty() => {
                let path = PathBuf::from(path);
                if !path.is_absolute() {
                    return Err(request_error("the recording path must be absolute"));
                }
                if let Some(parent) = path.parent()
                    && !parent.is_dir()
                {
                    return Err(request_error(format!(
                        "the recording directory {} does not exist",
                        parent.display()
                    )));
                }
                if path.exists() {
                    return Err(request_error(format!(
                        "the recording path {} already exists",
                        path.display()
                    )));
                }
                Some(path)
            }
            _ => None,
        };
        let colorway = match request.colorway.as_deref().map(str::trim) {
            Some(value) if !value.is_empty() => {
                if value.len() > 32
                    || !value
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
                {
                    return Err(request_error("a colorway is letters, digits, - or _"));
                }
                Some(value.to_owned())
            }
            _ => None,
        };
        if request.record_seconds.unwrap_or(0) > 3600 {
            return Err(request_error("a recording is at most 3600 seconds"));
        }
        for (name, value, limit) in [
            ("X", request.lin_vel_x, 0.2),
            ("Y", request.lin_vel_y, 0.1),
            ("angular", request.ang_vel_z, 0.5),
        ] {
            let Some(value) = value else { continue };
            if !value.is_finite() {
                return Err(request_error("an initial velocity must be finite"));
            }
            if value.abs() > limit {
                return Err(request_error(format!(
                    "the initial {name} velocity must be within ±{limit}"
                )));
            }
            if value != 0.0 && models.walking.is_none() {
                return Err(request_error(
                    "only a walking model takes a non-zero initial velocity",
                ));
            }
        }

        let mut args = Vec::new();
        push_arg(&mut args, "--walking", models.walking.as_deref());
        push_arg(&mut args, "--standing", models.standing.as_deref());
        push_arg(&mut args, "--sitstand", models.sitstand.as_deref());
        push_arg(&mut args, "--ground-pick", models.ground_pick.as_deref());
        push_arg(&mut args, "--kick-left", models.kick_left.as_deref());
        push_arg(&mut args, "--kick-right", models.kick_right.as_deref());
        push_arg(&mut args, "--scene", scene.as_deref());
        push_arg(&mut args, "--save-csv", save_csv.as_deref());
        push_value(&mut args, "--lin-vel-x", request.lin_vel_x);
        push_value(&mut args, "--lin-vel-y", request.lin_vel_y);
        push_value(&mut args, "--ang-vel-z", request.ang_vel_z);
        if request.new_cmd_obs
            || models.sitstand.is_some()
            || models.kick_left.is_some()
            || models.kick_right.is_some()
        {
            args.push("--new-cmd-obs".to_owned());
        }
        if request.no_bam {
            args.push("--no-bam".to_owned());
        }
        let command = format!(
            "{} {}",
            python.display(),
            std::iter::once(infer.display().to_string())
                .chain(args.iter().cloned())
                .collect::<Vec<_>>()
                .join(" ")
        );
        Ok(Self {
            python,
            infer,
            root,
            args,
            colorway,
            command,
        })
    }
}

fn spawn_output(viewer: Arc<Viewer>, stdout: bool) {
    let reader: Box<dyn Read + Send> = {
        let mut child = match viewer.child.lock() {
            Ok(child) => child,
            Err(_) => return,
        };
        let pipe: Option<Box<dyn Read + Send>> = if stdout {
            child
                .stdout
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>)
        } else {
            child
                .stderr
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>)
        };
        match pipe {
            Some(pipe) => pipe,
            None => return,
        }
    };
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(mut logs) = viewer.logs.lock() {
                if logs.len() == LOG_LINES {
                    logs.pop_front();
                }
                logs.push_back(line);
            }
        }
    });
}

fn spawn_frames(viewer: Arc<Viewer>, listener: TcpListener, sink: FrameSink) {
    std::thread::spawn(move || {
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        let stream = loop {
            if viewer.stop.load(Ordering::SeqCst) {
                return;
            }
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        *viewer.error.lock().unwrap() =
                            Some("the simulation did not connect its frame port".to_owned());
                        let _ = viewer.child.lock().map(|mut child| child.kill());
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => {
                    *viewer.error.lock().unwrap() =
                        Some(format!("accepting the frame port: {error}"));
                    return;
                }
            }
        };
        // macOS gives an accepted socket the listener's non-blocking flag; a
        // blocking stream is what lets the timeouts below take effect.
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        read_frames(viewer, stream, sink);
    });
}

/// Ask the viewer for the next frame with the camera motion collected since
/// the previous request.
fn request_frame(viewer: &Viewer, stream: &mut TcpStream) -> std::io::Result<()> {
    let camera = {
        let mut camera = viewer
            .camera
            .lock()
            .map_err(|_| std::io::Error::other("the camera lock is poisoned"))?;
        let snapshot = *camera;
        *camera = CameraInput::default();
        snapshot
    };
    write_request(stream, camera)
}

fn read_frames(viewer: Arc<Viewer>, mut stream: TcpStream, sink: FrameSink) {
    let mut header = [0_u8; 16];
    if let Err(error) = request_frame(&viewer, &mut stream) {
        note_end(&viewer, format!("sending a camera request: {error}"));
        return;
    }
    loop {
        if viewer.stop.load(Ordering::SeqCst) {
            return;
        }
        if let Err(error) = read_exact(&mut stream, &mut header) {
            note_end(&viewer, format!("reading a frame header: {error}"));
            return;
        }
        let width = u32::from_le_bytes(header[0..4].try_into().unwrap());
        let height = u32::from_le_bytes(header[4..8].try_into().unwrap());
        let time = f64::from_le_bytes(header[8..16].try_into().unwrap());
        if width == 0 || height == 0 || width > MAX_FRAME_SIDE || height > MAX_FRAME_SIDE {
            note_end(
                &viewer,
                format!("the simulation sent a {width}x{height} frame"),
            );
            return;
        }
        let mut rgba = vec![0_u8; width as usize * height as usize * 4];
        if let Err(error) = read_exact(&mut stream, &mut rgba) {
            note_end(&viewer, format!("reading a frame: {error}"));
            return;
        }
        // Queue the next frame before encoding this one: the viewer renders it
        // while this thread encodes and emits the current frame.
        if let Err(error) = request_frame(&viewer, &mut stream) {
            note_end(&viewer, format!("sending a camera request: {error}"));
            return;
        }
        if let Ok(mut slot) = viewer.time.lock() {
            *slot = time;
        }
        let Some(jpeg) = encode_jpeg(&rgba, width, height) else {
            warn!("skipping a frame that could not be encoded");
            continue;
        };
        let seq = viewer.seq.fetch_add(1, Ordering::SeqCst) + 1;
        sink(FramePayload {
            seq,
            width,
            height,
            time,
            jpeg,
        });
    }
}

fn note_end(viewer: &Viewer, message: String) {
    if viewer.stop.load(Ordering::SeqCst) {
        return;
    }
    let exited = viewer
        .child
        .lock()
        .ok()
        .and_then(|mut child| child.try_wait().ok())
        .flatten()
        .is_some();
    if exited {
        return;
    }
    if let Ok(mut error) = viewer.error.lock()
        && error.is_none()
    {
        *error = Some(message);
    }
}

/// Fill `buffer` from a socket that has a read timeout. A timeout is not the
/// end of the stream: the viewer can need longer than the timeout to render a
/// frame, and a partial read must keep the bytes it already received.
fn read_exact(stream: &mut TcpStream, buffer: &mut [u8]) -> std::io::Result<()> {
    let mut filled = 0;
    while filled < buffer.len() {
        match stream.read(&mut buffer[filled..]) {
            Ok(0) => return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof)),
            Ok(read) => filled += read,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn write_request(stream: &mut TcpStream, camera: CameraInput) -> std::io::Result<()> {
    let mut request = [0_u8; 48];
    for (index, value) in [
        camera.orbit_x,
        camera.orbit_y,
        camera.pan_x,
        camera.pan_y,
        camera.zoom,
        if camera.reset { 1.0 } else { 0.0 },
    ]
    .into_iter()
    .enumerate()
    {
        request[index * 8..index * 8 + 8].copy_from_slice(&value.to_le_bytes());
    }
    stream.write_all(&request)
}

fn encode_jpeg(rgba: &[u8], width: u32, height: u32) -> Option<String> {
    let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
    for pixel in rgba.chunks_exact(4) {
        rgb.extend_from_slice(&pixel[..3]);
    }
    let mut jpeg = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 78);
    encoder
        .encode(&rgb, width, height, image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(jpeg))
}

fn command_line(input: &ViewerInput) -> Result<String> {
    let allowed = match input.command.as_str() {
        "key" => matches!(input.args.as_slice(), [serde_json::Value::String(_)]),
        "drive" => input.args.len() == 3 && input.args.iter().all(serde_json::Value::is_number),
        "speed" => input.args.len() == 1 && input.args[0].is_number(),
        "push" => input.args.len() == 4 && input.args.iter().all(serde_json::Value::is_number),
        "action" => matches!(input.args.as_slice(), [serde_json::Value::String(path), duration]
            if Path::new(path).is_absolute() && Path::new(path).extension().is_some_and(|e|e.eq_ignore_ascii_case("onnx"))
            && duration.as_f64().is_some_and(|s|s==0.0 || (0.05..=600.0).contains(&s))),
        "endAction" | "reset" | "poseReset" => input.args.is_empty(),
        "pose" => {
            matches!(input.args.as_slice(), [serde_json::Value::String(_), value] if value.is_number())
        }
        "colorway" => matches!(input.args.as_slice(), [serde_json::Value::String(_)]),
        _ => false,
    };
    if !allowed {
        return Err(request_error(format!(
            "{} is not a simulation command with those arguments",
            input.command
        )));
    }
    let mut line = Vec::with_capacity(input.args.len() + 1);
    line.push(serde_json::Value::String(input.command.clone()));
    line.extend(input.args.iter().cloned());
    serde_json::to_string(&line)
        .map_err(|error| request_error(format!("encoding a simulation command: {error}")))
}

fn viewer_script() -> Result<PathBuf> {
    let directory = workspace::data_dir().join("viewer");
    std::fs::create_dir_all(&directory)
        .map_err(|error| state_error(format!("creating {}: {error}", directory.display())))?;
    let path = directory.join("studio_viewer.py");
    let current = std::fs::read(&path).ok();
    if current.as_deref() != Some(VIEWER_SCRIPT.as_bytes()) {
        let temporary = path.with_extension("py.tmp");
        std::fs::write(&temporary, VIEWER_SCRIPT)
            .map_err(|error| state_error(format!("writing {}: {error}", temporary.display())))?;
        std::fs::rename(&temporary, &path)
            .map_err(|error| state_error(format!("installing {}: {error}", path.display())))?;
    }
    Ok(path)
}

fn export_checkpoint(
    root: &Path,
    python: &Path,
    checkpoint: &Path,
    task: Option<&str>,
    directory: &Path,
) -> Result<PathBuf> {
    let task = task
        .map(str::trim)
        .filter(|task| !task.is_empty())
        .ok_or_else(|| request_error("choose the training task that produced this checkpoint"))?;
    if task.len() > 128 || task.chars().any(char::is_control) {
        return Err(request_error("the training task name is invalid"));
    }
    std::fs::create_dir_all(directory)
        .map_err(|error| state_error(format!("creating {}: {error}", directory.display())))?;
    let stem = checkpoint
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("checkpoint");
    let output = directory.join(format!("{stem}.onnx"));
    let fresh = std::fs::metadata(&output)
        .and_then(|metadata| metadata.modified())
        .ok()
        .zip(
            std::fs::metadata(checkpoint)
                .and_then(|metadata| metadata.modified())
                .ok(),
        )
        .is_some_and(|(output, checkpoint)| output >= checkpoint);
    if fresh {
        return Ok(output);
    }
    let script = root.join("scripts/export.py");
    require_file(&script, "export.py")?;
    info!(checkpoint = %checkpoint.display(), task, "exporting a checkpoint for simulation");
    let result = Command::new(python)
        .arg(&script)
        .arg(task)
        .arg("--checkpoint-file")
        .arg(checkpoint)
        .arg("--onnx-file")
        .arg(&output)
        .args(["--num-envs", "1"])
        .arg("--device")
        .arg("cpu")
        .current_dir(root)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| launch_error(format!("exporting {}: {error}", checkpoint.display())))?;
    if !result.status.success() || !output.is_file() {
        let tail = String::from_utf8_lossy(&result.stderr);
        let tail: Vec<&str> = tail.lines().rev().take(8).collect();
        return Err(launch_error(format!(
            "exporting the checkpoint failed: {}",
            tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
        )));
    }
    Ok(output)
}

fn push_arg(args: &mut Vec<String>, flag: &str, value: Option<&Path>) {
    if let Some(value) = value {
        args.push(flag.to_owned());
        args.push(value.to_string_lossy().into_owned());
    }
}

fn push_value(args: &mut Vec<String>, flag: &str, value: Option<f64>) {
    if let Some(value) = value {
        args.push(flag.to_owned());
        args.push(value.to_string());
    }
}

fn directory(value: &str, what: &str) -> Result<PathBuf> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(request_error(format!("a path to {what} is required")));
    }
    let path = PathBuf::from(trimmed);
    if !path.is_dir() {
        return Err(request_error(format!(
            "{what}: {} is not a directory",
            path.display()
        )));
    }
    Ok(path)
}

fn optional_file(value: Option<&str>, what: &str) -> Result<Option<PathBuf>> {
    match value.map(str::trim) {
        Some(path) if !path.is_empty() => existing(path, what).map(Some),
        _ => Ok(None),
    }
}

fn existing(value: &str, what: &str) -> Result<PathBuf> {
    let path = PathBuf::from(value.trim());
    if !path.is_absolute() {
        return Err(request_error(format!("{what} must be an absolute path")));
    }
    require_file(&path, what)?;
    Ok(path)
}

fn require_file(path: &Path, what: &str) -> Result<()> {
    if !path.is_file() {
        return Err(request_error(format!(
            "{what} not found: {}",
            path.display()
        )));
    }
    Ok(())
}

fn request_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::WorkspaceRequest, message.into())
}

fn state_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::WorkspaceState, message.into())
}

fn launch_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::RuntimeLaunch, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(root: &Path) -> ViewerRequest {
        ViewerRequest {
            rl_root: root.to_string_lossy().into_owned(),
            slots: ViewerSlots::default(),
            scene: None,
            save_csv: None,
            record_seconds: None,
            colorway: None,
            lin_vel_x: None,
            lin_vel_y: None,
            ang_vel_z: None,
            new_cmd_obs: false,
            no_bam: true,
            python: None,
        }
    }

    #[cfg(unix)]
    fn slot(path: &Path) -> Option<ViewerSlot> {
        Some(ViewerSlot {
            path: path.to_string_lossy().into_owned(),
            task: None,
        })
    }

    fn write(path: &Path, contents: &str, executable: bool) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, contents).unwrap();
        if executable {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn a_request_without_a_model_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let error = Spec::validate(&request(directory.path())).unwrap_err();
        assert_eq!(error.code(), ErrorCode::WorkspaceRequest);
    }

    #[test]
    fn a_scene_must_be_an_xml_file() {
        let directory = tempfile::tempdir().unwrap();
        let model = directory.path().join("walking.onnx");
        std::fs::write(&model, b"x").unwrap();
        let scene = directory.path().join("scene.txt");
        std::fs::write(&scene, b"x").unwrap();
        let mut request = request(directory.path());
        request.slots.walking = slot(&model);
        request.scene = Some(scene.to_string_lossy().into_owned());
        let error = Spec::validate(&request).unwrap_err();
        assert_eq!(error.code(), ErrorCode::WorkspaceRequest);
    }

    #[test]
    fn a_recording_path_must_be_absolute() {
        let directory = tempfile::tempdir().unwrap();
        let model = directory.path().join("walking.onnx");
        std::fs::write(&model, b"x").unwrap();
        let mut request = request(directory.path());
        request.slots.walking = slot(&model);
        request.save_csv = Some("recording.csv".to_owned());
        let error = Spec::validate(&request).unwrap_err();
        assert_eq!(error.code(), ErrorCode::WorkspaceRequest);
    }

    #[cfg(unix)]
    #[test]
    fn an_initial_velocity_outside_the_trainer_range_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join("scripts")).unwrap();
        std::fs::write(
            directory.path().join("scripts/infer_policy.py"),
            b"# fake\n",
        )
        .unwrap();
        write(
            &directory.path().join(".venv/bin/python"),
            "#!/bin/sh\n",
            true,
        );
        let model = directory.path().join("standing.onnx");
        std::fs::write(&model, b"x").unwrap();
        let mut request = request(directory.path());
        request.slots.standing = slot(&model);
        request.lin_vel_x = Some(0.3);
        let error = Spec::validate(&request).unwrap_err();
        assert_eq!(error.code(), ErrorCode::WorkspaceRequest);
        assert!(error.to_string().contains("±0.2"), "{error}");

        request.lin_vel_x = Some(0.1);
        let error = Spec::validate(&request).unwrap_err();
        assert!(error.to_string().contains("walking model"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_recording_path_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join("scripts")).unwrap();
        std::fs::write(
            directory.path().join("scripts/infer_policy.py"),
            b"# fake\n",
        )
        .unwrap();
        write(
            &directory.path().join(".venv/bin/python"),
            "#!/bin/sh\n",
            true,
        );
        let model = directory.path().join("walking.onnx");
        std::fs::write(&model, b"x").unwrap();
        let recording = directory.path().join("taken.csv");
        std::fs::write(&recording, b"x").unwrap();
        let mut request = request(directory.path());
        request.slots.walking = slot(&model);
        request.save_csv = Some(recording.to_string_lossy().into_owned());
        let error = Spec::validate(&request).unwrap_err();
        assert!(error.to_string().contains("already exists"), "{error}");
    }

    #[test]
    fn the_command_names_every_choice() {
        let directory = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            std::fs::create_dir_all(directory.path().join("scripts")).unwrap();
            std::fs::write(
                directory.path().join("scripts/infer_policy.py"),
                b"# fake\n",
            )
            .unwrap();
            write(
                &directory.path().join(".venv/bin/python"),
                "#!/bin/sh\n",
                true,
            );
        }
        let model = directory.path().join("walking.onnx");
        std::fs::write(&model, b"x").unwrap();
        let mut request = request(directory.path());
        request.slots.walking = slot(&model);
        request.lin_vel_x = Some(0.1);
        request.new_cmd_obs = true;
        #[cfg(not(unix))]
        return;
        #[cfg(unix)]
        let spec = Spec::validate(&request).unwrap();
        assert!(spec.command.contains("--walking"));
        assert!(spec.command.contains("--lin-vel-x 0.1"));
        assert!(spec.command.contains("--new-cmd-obs"));
    }

    #[test]
    fn official_models_and_project_are_discovered() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path();
        for relative in OFFICIAL_MODELS {
            let path = config.join("official-models").join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"x").unwrap();
        }
        let project = config.join("runtimes/wonderduck-abc/project");
        std::fs::create_dir_all(project.join("scripts")).unwrap();
        std::fs::create_dir_all(project.join(".venv/bin")).unwrap();
        std::fs::create_dir_all(project.join(INFERENCE_SCENE).parent().unwrap()).unwrap();
        std::fs::write(project.join("scripts/infer_policy.py"), b"# fake\n").unwrap();
        std::fs::write(project.join(".venv/bin/python"), b"# fake\n").unwrap();
        std::fs::write(project.join(INFERENCE_SCENE), b"<mujoco/>").unwrap();

        let found = discover(config);
        assert_eq!(found.models.len(), 6);
        assert!(found.models.iter().all(Option::is_some));
        let expected = project.to_string_lossy().into_owned();
        assert_eq!(found.project.as_deref(), Some(expected.as_str()));
        let scene = project.join(INFERENCE_SCENE);
        assert_eq!(
            found.scene.as_deref(),
            Some(scene.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn a_missing_wonderl_installation_yields_no_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let found = discover(&directory.path().join("WonderRL"));
        assert_eq!(found.models.len(), 6);
        assert!(found.models.iter().all(Option::is_none));
        assert_eq!(found.project, None);
        assert_eq!(found.scene, None);
    }

    #[cfg(unix)]
    #[test]
    fn the_preview_names_the_same_command_without_starting() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(root.join("scripts/infer_policy.py"), b"# fake\n").unwrap();
        write(&root.join(".venv/bin/python"), "#!/bin/sh\n", true);
        let model = root.join("walking.onnx");
        std::fs::write(&model, b"x").unwrap();
        let mut request = request(root);
        request.slots.walking = slot(&model);

        let state = ViewerState::new();
        let preview = state.preview(request.clone()).unwrap();
        assert_eq!(preview, Spec::validate(&request).unwrap().command);

        request.save_csv = Some("auto".to_owned());
        let preview = state.preview(request).unwrap();
        assert!(preview.contains("--save-csv"), "{preview}");
        assert!(preview.contains(".studio/exports/sim-"), "{preview}");
    }

    #[cfg(unix)]
    #[test]
    fn a_checkpoint_slot_is_exported_before_the_start() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(root.join("scripts/infer_policy.py"), b"# fake\n").unwrap();
        std::fs::write(root.join("scripts/export.py"), b"# fake\n").unwrap();
        write(
            &root.join(".venv/bin/python"),
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = \"--onnx-file\" ]; then out=\"$2\"; fi\n  shift\ndone\nprintf exported > \"$out\"\n",
            true,
        );
        let checkpoint = root.join("walk-300.pt");
        std::fs::write(&checkpoint, b"pt").unwrap();
        let mut request = request(root);
        request.slots.walking = Some(ViewerSlot {
            path: checkpoint.to_string_lossy().into_owned(),
            task: Some("walk".to_owned()),
        });
        let spec = Spec::validate(&request).unwrap();
        assert!(spec.args.contains(&"--walking".to_owned()));
        assert!(
            !spec.command.contains(".pt"),
            "the command must name the export, not the checkpoint: {}",
            spec.command
        );
        assert!(spec.command.contains("walk-300.onnx"), "{}", spec.command);
    }

    #[test]
    fn every_slot_reaches_the_command_line() {
        let directory = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            std::fs::create_dir_all(directory.path().join("scripts")).unwrap();
            std::fs::write(
                directory.path().join("scripts/infer_policy.py"),
                b"# fake\n",
            )
            .unwrap();
            write(
                &directory.path().join(".venv/bin/python"),
                "#!/bin/sh\n",
                true,
            );
        }
        let model = directory.path().join("policy.onnx");
        std::fs::write(&model, b"x").unwrap();
        let mut request = request(directory.path());
        request.slots.walking = slot(&model);
        request.slots.standing = slot(&model);
        request.slots.sitstand = slot(&model);
        request.slots.ground_pick = slot(&model);
        request.slots.kick_left = slot(&model);
        request.slots.kick_right = slot(&model);
        #[cfg(not(unix))]
        return;
        #[cfg(unix)]
        {
            let spec = Spec::validate(&request).unwrap();
            for flag in [
                "--walking",
                "--standing",
                "--sitstand",
                "--ground-pick",
                "--kick-left",
                "--kick-right",
                "--new-cmd-obs",
            ] {
                assert!(spec.args.contains(&flag.to_owned()), "{flag} missing");
            }
        }
    }

    #[test]
    fn a_command_with_the_wrong_shape_is_refused() {
        let error = command_line(&ViewerInput {
            command: "speed".to_owned(),
            args: vec![serde_json::Value::String("fast".to_owned())],
        })
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::WorkspaceRequest);
        assert!(
            command_line(&ViewerInput {
                command: "speed".to_owned(),
                args: vec![serde_json::json!(1.5)],
            })
            .unwrap()
            .contains("speed")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_checkpoint_is_exported_once_and_reused() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("root");
        write(&root.join("scripts/export.py"), "# fake\n", false);
        let counter = directory.path().join("calls");
        let python = directory.path().join("python");
        write(
            &python,
            &format!(
                "#!/bin/sh\necho x >> {}\nwhile [ $# -gt 0 ]; do\n\
                 if [ \"$1\" = \"--num-envs\" ]; then envs=\"$2\"; fi\n\
                 if [ \"$1\" = \"--onnx-file\" ]; then out=\"$2\"; fi\nshift\ndone\n\
                 [ \"$envs\" = 1 ] || exit 1\n\
                 printf exported > \"$out\"\n",
                counter.display()
            ),
            true,
        );
        let checkpoint = root.join("walk-0001.pt");
        std::fs::write(&checkpoint, b"pt").unwrap();
        let exports = directory.path().join("exports");

        let output =
            export_checkpoint(&root, &python, &checkpoint, Some("walk"), &exports).unwrap();
        assert_eq!(std::fs::read_to_string(&output).unwrap(), "exported");
        export_checkpoint(&root, &python, &checkpoint, Some("walk"), &exports).unwrap();
        assert_eq!(std::fs::read_to_string(counter).unwrap(), "x\n");
    }

    #[test]
    fn a_checkpoint_without_a_task_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let checkpoint = directory.path().join("walk.pt");
        std::fs::write(&checkpoint, b"pt").unwrap();
        let python = directory.path().join("python");
        let error = export_checkpoint(
            directory.path(),
            &python,
            &checkpoint,
            None,
            &directory.path().join("exports"),
        )
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::WorkspaceRequest);
        assert!(error.to_string().contains("training task"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_export_is_reported_as_a_launch_error() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("root");
        write(&root.join("scripts/export.py"), "# fake\n", false);
        let python = directory.path().join("python");
        write(&python, "#!/bin/sh\necho boom >&2\nexit 1\n", true);
        let checkpoint = root.join("walk.pt");
        std::fs::write(&checkpoint, b"pt").unwrap();
        let error = export_checkpoint(
            &root,
            &python,
            &checkpoint,
            Some("walk"),
            &directory.path().join("exports"),
        )
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::RuntimeLaunch);
        assert!(error.to_string().contains("boom"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_fake_viewer_streams_frames_and_stops() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(root.join("scripts/infer_policy.py"), b"# fake\n").unwrap();
        let model = root.join("walking.onnx");
        std::fs::write(&model, b"x").unwrap();
        let fake = r#"#!/usr/bin/env python3
import socket, struct, sys, time
port = int(sys.argv[2])
with socket.create_connection(("127.0.0.1", port), timeout=5) as connection:
    connection.settimeout(5)
    for index in range(3):
        connection.recv(48)
        frame = bytes([255, 0, 0, 255]) * 4
        connection.sendall(struct.pack("<IId", 2, 2, float(index)))
        connection.sendall(frame)
        time.sleep(0.01)
"#;
        write(&root.join(".venv/bin/python"), fake, true);

        let frames = Arc::new(Mutex::new(Vec::new()));
        let sink: FrameSink = {
            let frames = Arc::clone(&frames);
            Arc::new(move |payload| frames.lock().unwrap().push(payload))
        };
        let state = ViewerState::new();
        let mut request = request(root);
        request.slots.walking = slot(&model);
        let facts = state.start(request, sink).unwrap();
        assert!(facts.pid > 0);
        let deadline = Instant::now() + Duration::from_secs(5);
        while frames.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let frames = frames.lock().unwrap();
        assert!(
            !frames.is_empty(),
            "the fake viewer sent no frame; status: {:?}",
            state.status().unwrap()
        );
        assert_eq!(frames[0].width, 2);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&frames[0].jpeg)
            .unwrap();
        let image = image::load_from_memory(&bytes).unwrap();
        assert_eq!(image.width(), 2);
        drop(frames);
        state.stop().unwrap();
        assert!(!state.status().unwrap().running);
    }

    #[test]
    fn a_viewer_that_exits_does_not_block_the_next_start() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(root.join("scripts/infer_policy.py"), b"# fake\n").unwrap();
        let model = root.join("walking.onnx");
        std::fs::write(&model, b"x").unwrap();
        write(&root.join(".venv/bin/python"), "#!/bin/sh\nexit 0\n", true);

        let state = ViewerState::new();
        let request = || {
            let mut request = request(root);
            request.slots.walking = slot(&model);
            request
        };
        let sink: FrameSink = Arc::new(|_| {});

        state.start(request(), Arc::clone(&sink)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while state.status().unwrap().running && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !state.status().unwrap().running,
            "the fake viewer did not exit"
        );

        let facts = state
            .start(request(), sink)
            .expect("a viewer that exited must not block the next start");
        assert!(facts.pid > 0);
        state.stop().unwrap();
    }

    #[test]
    fn a_slow_frame_survives_the_read_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let writer = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(address).unwrap();
            stream.write_all(&[1, 2, 3]).unwrap();
            std::thread::sleep(Duration::from_millis(150));
            stream.write_all(&[4, 5, 6]).unwrap();
        });
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let mut buffer = [0_u8; 6];
        read_exact(&mut stream, &mut buffer).unwrap();
        assert_eq!(buffer, [1, 2, 3, 4, 5, 6]);
        writer.join().unwrap();
    }
}
