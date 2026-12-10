//! Training run state and history, owned by the Tauri shell.
//!
//! One run at a time, like the simulation twin: a second `train` on the same
//! machine would compete for the GPU and for the `uv` environment. The runtime
//! crate owns the command, the log parsing and the checkpoint scan; this module
//! owns where jobs live on disk and what survives a restart.
//!
//! History is one JSON record per job, written when the run starts and again
//! when it stops. A record still marked `running` when the app is not running
//! that job is shown as `interrupted`: the child is gone, so claiming otherwise
//! would be a lie about what the process did.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use studio_core::util::time::unix_millis;
use studio_core::{Error, ErrorCode, Result};
use studio_runtime::{
    CurvePoint, TrainingJob, TrainingProgress, TrainingResume, TrainingSpec, TrainingTarget,
    list_checkpoints, list_tasks,
};
use tracing::{info, warn};

/// How much of a run's log the status and details return.
const LOG_LINES: usize = 400;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TrainingPhase {
    #[default]
    Running,
    Completed,
    Stopped,
    Failed,
    Interrupted,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrainingRecord {
    pub id: String,
    pub task: String,
    pub target: TrainingTarget,
    pub iterations: u32,
    pub num_envs: u32,
    pub seed: u64,
    pub save_interval: u32,
    pub run_name: String,
    pub started_at: u64,
    pub finished_at: Option<u64>,
    pub phase: TrainingPhase,
    pub log_file: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrainingRequest {
    pub target: TrainingTarget,
    pub task: String,
    pub iterations: u32,
    pub num_envs: u32,
    pub seed: u64,
    pub save_interval: u32,
    #[serde(default)]
    pub resume: Option<TrainingResume>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrainingView {
    pub record: TrainingRecord,
    pub progress: TrainingProgress,
    pub curve: Vec<CurvePoint>,
    pub logs: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrainingStatus {
    pub running: bool,
    pub view: Option<TrainingView>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    pub record: TrainingRecord,
    pub progress: TrainingProgress,
    pub curve: Vec<CurvePoint>,
    pub checkpoints: Vec<u32>,
    pub logs: Vec<String>,
}

struct Running {
    record: TrainingRecord,
    job: TrainingJob,
}

/// The one training run this shell may own, and the history beside it.
#[derive(Clone)]
pub struct TrainingState {
    root: PathBuf,
    running: Arc<Mutex<Option<Running>>>,
}

impl TrainingState {
    pub fn new() -> Self {
        Self::with_root(default_root())
    }

    /// A state rooted at an explicit directory. Tests use this; the app uses
    /// the platform's data directory.
    pub fn with_root(root: PathBuf) -> Self {
        Self {
            root,
            running: Arc::new(Mutex::new(None)),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Read the live registry from the target. Blocking: the caller runs it off
    /// the event loop.
    pub fn tasks(&self, target: &TrainingTarget) -> Result<Vec<String>> {
        list_tasks(target)
    }

    pub fn start(&self, request: TrainingRequest) -> Result<TrainingView> {
        let mut slot = self.lock()?;
        if slot
            .as_ref()
            .is_some_and(|running| running.record.phase == TrainingPhase::Running)
        {
            return Err(launch("a training run is already active"));
        }
        *slot = None;
        std::fs::create_dir_all(&self.root).map_err(|error| {
            job(format!(
                "creating the training directory {}: {error}",
                self.root.display()
            ))
        })?;

        let started_at = now();
        let id = self.unique_id(started_at);
        let job_dir = self.root.join(&id);
        let spec = TrainingSpec {
            target: request.target.clone(),
            task: request.task.clone(),
            iterations: request.iterations,
            num_envs: request.num_envs,
            seed: request.seed,
            save_interval: request.save_interval,
            run_name: format!("studio-{id}"),
            resume: request.resume.clone(),
        };
        let mut job = TrainingJob::new(spec, &job_dir)?;
        job.start()?;
        let record = TrainingRecord {
            id,
            task: request.task,
            target: request.target,
            iterations: request.iterations,
            num_envs: request.num_envs,
            seed: request.seed,
            save_interval: request.save_interval,
            run_name: job.run_name().to_owned(),
            started_at,
            finished_at: None,
            phase: TrainingPhase::Running,
            log_file: job.log_file().to_string_lossy().into_owned(),
        };
        self.persist(&record)?;
        info!(task = %record.task, run = %record.run_name, "training started");
        let view = view_of(&record, &job);
        *slot = Some(Running { record, job });
        Ok(view)
    }

    pub fn stop(&self) -> Result<Option<TrainingView>> {
        let mut slot = self.lock()?;
        let Some(running) = slot.as_mut() else {
            return Ok(None);
        };
        running.job.stop()?;
        self.finish(running, TrainingPhase::Stopped);
        Ok(Some(view_of(&running.record, &running.job)))
    }

    /// Poll the run and report it. A finished run stays in the slot so its
    /// progress and log tail remain visible until another run replaces it.
    pub fn status(&self) -> Result<TrainingStatus> {
        let mut slot = self.lock()?;
        let Some(running) = slot.as_mut() else {
            return Ok(TrainingStatus::default());
        };
        let status = running.job.poll()?;
        if running.record.phase == TrainingPhase::Running {
            match status {
                studio_runtime::Status::Stopped => {
                    self.finish(running, TrainingPhase::Completed);
                }
                studio_runtime::Status::Failed => {
                    self.finish(running, TrainingPhase::Failed);
                }
                studio_runtime::Status::Running => {}
            }
        }
        Ok(TrainingStatus {
            running: running.record.phase == TrainingPhase::Running,
            view: Some(view_of(&running.record, &running.job)),
        })
    }

    /// Checkpoints of the active run. Over SSH this is a round trip, so it is a
    /// separate command the UI asks for rather than part of the poll.
    pub fn checkpoints(&self) -> Result<Vec<u32>> {
        let slot = self.lock()?;
        match slot.as_ref() {
            Some(running) => running.job.checkpoints(),
            None => Ok(Vec::new()),
        }
    }

    pub fn history(&self) -> Result<Vec<TrainingRecord>> {
        let mut records = Vec::new();
        let entries = match std::fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(records),
            Err(error) => {
                return Err(job(format!(
                    "reading the training directory {}: {error}",
                    self.root.display()
                )));
            }
        };
        for entry in entries.map_while(std::result::Result::ok) {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
                continue;
            }
            match read_record(&path) {
                Ok(record) => records.push(self.recovered(record)),
                Err(error) => warn!(path = %path.display(), %error, "skipping a training record"),
            }
        }
        records.sort_by(|left, right| right.started_at.cmp(&left.started_at));
        Ok(records)
    }

    /// One finished job, read back from its record and log file.
    pub fn job(&self, id: &str) -> Result<JobView> {
        identifier(id)?;
        let record = self.recovered(read_record(&self.record_path(id))?);
        let log_file = PathBuf::from(&record.log_file);
        let text = studio_runtime::training::tail(&log_file, 4 * 1024 * 1024).unwrap_or_default();
        let logs = lines(&text);
        Ok(JobView {
            progress: studio_runtime::parse_progress(&text),
            curve: studio_runtime::parse_curve(&text),
            checkpoints: list_checkpoints(&record.target, &record.run_name).unwrap_or_default(),
            record,
            logs,
        })
    }

    pub fn checkpoint(
        &self,
        id: &str,
        iteration: u32,
    ) -> Result<(studio_runtime::training::TrainingCheckpoint, String)> {
        identifier(id)?;
        let record = read_record(&self.record_path(id))?;
        let path = studio_runtime::training::training_checkpoint(
            &record.target,
            &record.run_name,
            iteration,
        )?;
        Ok((path, record.task))
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Option<Running>>> {
        self.running
            .lock()
            .map_err(|_| Error::with_code(ErrorCode::Internal, "the training lock is poisoned"))
    }

    fn record_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.json"))
    }

    fn unique_id(&self, started_at: u64) -> String {
        let mut id = started_at.to_string();
        let mut suffix = 0;
        while self.record_path(&id).exists() {
            suffix += 1;
            id = format!("{started_at}-{suffix}");
        }
        id
    }

    fn persist(&self, record: &TrainingRecord) -> Result<()> {
        let path = self.record_path(&record.id);
        let temporary = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(record)
            .map_err(|error| job(format!("encoding training record: {error}")))?;
        std::fs::write(&temporary, bytes).map_err(|error| {
            job(format!(
                "writing training record {}: {error}",
                temporary.display()
            ))
        })?;
        std::fs::rename(&temporary, &path).map_err(|error| {
            job(format!(
                "publishing training record {}: {error}",
                path.display()
            ))
        })
    }

    fn finish(&self, running: &mut Running, phase: TrainingPhase) {
        running.record.phase = phase;
        running.record.finished_at = Some(now());
        if let Err(error) = self.persist(&running.record) {
            warn!(error = %error.coded(), "could not persist the finished training record");
        }
    }

    /// A record claiming to be running cannot be, unless this state owns it.
    fn recovered(&self, mut record: TrainingRecord) -> TrainingRecord {
        let owned = self
            .running
            .lock()
            .map(|slot| {
                slot.as_ref()
                    .is_some_and(|running| running.record.id == record.id)
            })
            .unwrap_or(false);
        if record.phase == TrainingPhase::Running && !owned {
            record.phase = TrainingPhase::Interrupted;
        }
        record
    }
}

impl Default for TrainingState {
    fn default() -> Self {
        Self::new()
    }
}

fn view_of(record: &TrainingRecord, job: &TrainingJob) -> TrainingView {
    TrainingView {
        record: record.clone(),
        progress: job.progress(),
        curve: job.curve(),
        logs: lines(&job.log_tail()),
    }
}

fn read_record(path: &Path) -> Result<TrainingRecord> {
    let bytes = std::fs::read(path).map_err(|error| {
        job(format!(
            "reading training record {}: {error}",
            path.display()
        ))
    })?;
    serde_json::from_slice(&bytes).map_err(|error| {
        job(format!(
            "parsing training record {}: {error}",
            path.display()
        ))
    })
}

fn lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if lines.len() > LOG_LINES {
        lines.drain(..lines.len() - LOG_LINES);
    }
    lines
}

/// The directory job records live in.
fn default_root() -> PathBuf {
    crate::workspace::training_dir()
}

fn now() -> u64 {
    u64::try_from(unix_millis()).unwrap_or(u64::MAX)
}

fn identifier(id: &str) -> Result<()> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-');
    if valid {
        Ok(())
    } else {
        Err(Error::with_code(
            ErrorCode::WorkspaceRequest,
            "not a training job id",
        ))
    }
}

fn launch(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::TrainingLaunch, message.into())
}

fn job(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::TrainingJob, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn fake_uv(directory: &Path) -> TrainingTarget {
        use std::os::unix::fs::PermissionsExt;

        let uv = directory.join("uv");
        std::fs::write(
            &uv,
            r#"#!/bin/sh
if [ "$2" = "list-envs" ]; then
  printf '| 1  | Mjlab-Velocity-Flat-MicroDuck |\n'
  exit 0
fi
printf '  Learning iteration 1/5\n'
printf '  Mean reward: 1.50\n'
sleep 30
"#,
        )
        .unwrap();
        std::fs::set_permissions(&uv, std::fs::Permissions::from_mode(0o755)).unwrap();
        TrainingTarget::Local {
            uv: uv.to_string_lossy().into_owned(),
            root: directory.to_string_lossy().into_owned(),
        }
    }

    fn request(target: TrainingTarget) -> TrainingRequest {
        TrainingRequest {
            target,
            task: "Mjlab-Velocity-Flat-MicroDuck".to_owned(),
            iterations: 5,
            num_envs: 64,
            seed: 7,
            save_interval: 1,
            resume: None,
        }
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "needs STUDIO_EXPORT_PROJECT, STUDIO_EXPORT_CHECKPOINT and STUDIO_EXPORT_TASK"]
    fn a_real_imported_pt_resumes_training_and_returns_a_new_checkpoint_to_models() {
        use crate::models::ModelState;
        use std::time::{Duration, Instant};

        let scratch = tempfile::tempdir().unwrap();
        let project = PathBuf::from(std::env::var_os("STUDIO_EXPORT_PROJECT").unwrap());
        std::os::unix::fs::symlink(project.join(".venv"), scratch.path().join(".venv")).unwrap();
        let models = ModelState::with_root(scratch.path().join("models"));
        let source = models
            .import(&std::env::var("STUDIO_EXPORT_CHECKPOINT").unwrap())
            .unwrap();
        let training = TrainingState::with_root(scratch.path().join("jobs"));
        let mut spec = request(TrainingTarget::Local {
            root: scratch.path().display().to_string(),
            uv: "uv".into(),
        });
        spec.task = std::env::var("STUDIO_EXPORT_TASK").unwrap();
        spec.iterations = 1;
        spec.num_envs = 1;
        spec.resume = Some(TrainingResume::File {
            path: models.path(&source.id).unwrap(),
        });
        let job = training.start(spec).unwrap();
        let deadline = Instant::now() + Duration::from_secs(180);
        while training.status().unwrap().running {
            assert!(Instant::now() < deadline, "training timed out");
            std::thread::sleep(Duration::from_millis(200));
        }
        let result = training.job(&job.record.id).unwrap();
        assert_eq!(
            result.record.phase,
            TrainingPhase::Completed,
            "{:?}",
            result.logs
        );
        let iteration = *result
            .checkpoints
            .last()
            .expect("training produced a checkpoint");
        let (checkpoint, task) = training.checkpoint(&job.record.id, iteration).unwrap();
        let imported = models.import_checkpoint(&checkpoint, task.clone()).unwrap();
        assert_eq!(imported.task.as_deref(), Some(task.as_str()));
        assert_ne!(imported.sha256, source.sha256);
        assert!(PathBuf::from(models.path(&imported.id).unwrap()).is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_run_is_started_polled_stopped_and_remembered() {
        let directory = tempfile::tempdir().unwrap();
        let state = TrainingState::with_root(directory.path().join("jobs"));
        let target = fake_uv(directory.path());
        assert_eq!(
            state.tasks(&target).unwrap(),
            ["Mjlab-Velocity-Flat-MicroDuck"]
        );

        let started = state.start(request(target.clone())).unwrap();
        assert_eq!(started.record.phase, TrainingPhase::Running);
        assert!(started.record.run_name.starts_with("studio-"));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut view = state.status().unwrap();
        while view
            .view
            .as_ref()
            .is_none_or(|view| view.progress.mean_reward.is_none())
        {
            assert!(std::time::Instant::now() < deadline, "no progress");
            std::thread::sleep(std::time::Duration::from_millis(20));
            view = state.status().unwrap();
        }
        let running = view.view.unwrap();
        assert_eq!(running.progress.iteration, Some(1));
        assert_eq!(running.progress.mean_reward, Some(1.5));
        assert_eq!(running.curve.len(), 1);

        let stopped = state.stop().unwrap().unwrap();
        assert_eq!(stopped.record.phase, TrainingPhase::Stopped);
        assert!(stopped.record.finished_at.is_some());

        let history = state.history().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].phase, TrainingPhase::Stopped);

        let details = state.job(&stopped.record.id).unwrap();
        assert_eq!(details.progress.mean_reward, Some(1.5));
        assert_eq!(details.record.task, "Mjlab-Velocity-Flat-MicroDuck");
        let run = directory
            .path()
            .join("logs/rsl_rl/studio")
            .join(format!("date_{}", details.record.run_name));
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("model_1.pt"), b"checkpoint").unwrap();
        let (path, task) = state.checkpoint(&stopped.record.id, 1).unwrap();
        let models = crate::models::ModelState::with_root(directory.path().join("models"));
        let record = models.import_checkpoint(&path, task.clone()).unwrap();
        let resolved = models.resolve(&record.id).unwrap();
        assert_eq!(resolved.task.as_deref(), Some(details.record.task.as_str()));
        assert_eq!(std::fs::read(resolved.path).unwrap(), b"checkpoint");
        assert_eq!(models.import_checkpoint(&path, task).unwrap().id, record.id);
    }

    #[cfg(unix)]
    #[test]
    fn a_second_run_is_refused_while_one_is_active() {
        let directory = tempfile::tempdir().unwrap();
        let state = TrainingState::with_root(directory.path().join("jobs"));
        let target = fake_uv(directory.path());
        let first = state.start(request(target.clone())).unwrap();
        let error = state.start(request(target)).unwrap_err();
        assert_eq!(error.code(), ErrorCode::TrainingLaunch);
        state.stop().unwrap();
        // Once stopped, the slot no longer blocks a new run.
        let second = state.start(request(TrainingTarget::Local {
            uv: "/definitely/not/uv".to_owned(),
            root: directory.path().to_string_lossy().into_owned(),
        }));
        assert!(second.is_err(), "a missing uv must fail to start");
        assert_ne!(first.record.id, String::new());
    }

    #[test]
    fn a_record_left_running_by_a_previous_process_reads_as_interrupted() {
        let directory = tempfile::tempdir().unwrap();
        let state = TrainingState::with_root(directory.path().to_path_buf());
        let record = TrainingRecord {
            id: "123".to_owned(),
            task: "task".to_owned(),
            target: TrainingTarget::Local {
                uv: "uv".to_owned(),
                root: directory.path().to_string_lossy().into_owned(),
            },
            iterations: 1,
            num_envs: 1,
            seed: 0,
            save_interval: 1,
            run_name: "studio-123".to_owned(),
            started_at: 123,
            finished_at: None,
            phase: TrainingPhase::Running,
            log_file: directory
                .path()
                .join("train.log")
                .to_string_lossy()
                .into_owned(),
        };
        state.persist(&record).unwrap();
        let history = state.history().unwrap();
        assert_eq!(history[0].phase, TrainingPhase::Interrupted);
    }

    #[test]
    fn a_job_id_cannot_escape_the_history_directory() {
        let directory = tempfile::tempdir().unwrap();
        let state = TrainingState::with_root(directory.path().to_path_buf());
        for id in ["../secret", "a/b", "", "a b"] {
            assert_eq!(
                state.job(id).unwrap_err().code(),
                ErrorCode::WorkspaceRequest,
                "{id}"
            );
        }
    }
}
