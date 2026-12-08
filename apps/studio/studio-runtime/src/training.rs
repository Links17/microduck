//! Orchestrate a training run and read what it produces.
//!
//! The studio does not implement RL: it starts the repository's own `uv run
//! train`, keeps the output, and reads back the progress and checkpoints that
//! run writes. The command shape mirrors `microduck_rl`'s README:
//!
//! ```text
//! uv run train Mjlab-Velocity-Flat-MicroDuck --env.scene.num-envs 4096 \
//!     --agent.max-iterations 300 --agent.logger tensorboard ...
//! ```
//!
//! The run writes `<root>/logs/rsl_rl/studio/<timestamp>_<run-name>/`, whose
//! `model_<iteration>.pt` files are the checkpoints the Models panel imports.
//! rsl_rl prints its progress block to stdout, so the log file the supervisor
//! captures is also the progress source; no TensorBoard reader is needed.
//!
//! Over SSH the same command runs through the system `ssh`, reusing the user's
//! agent, `~/.ssh/config` and `known_hosts`. `BatchMode=yes` is required: the
//! app has no terminal to answer a password prompt, so a host that needs one
//! must fail instead of hanging.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use studio_core::{Error, ErrorCode, Result};
use tracing::info;

use crate::supervisor::{LaunchSpec, Status, Supervisor, SupervisorConfig};

/// Runs live under one experiment, so their directory can be found from the
/// run name rather than by guessing which experiment the user chose.
pub const EXPERIMENT: &str = "studio";

/// The largest tail of a job log the curve and progress readers look at.
const LOG_TAIL_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum TrainingTarget {
    /// `uv` runs on this machine, in `root`.
    Local { uv: String, root: String },
    /// `ssh host` runs `uv` in `root` on the remote machine.
    Ssh { host: String, root: String },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[serde(untagged)]
pub enum TrainingResume {
    Run { run: String, checkpoint: String },
    File { path: String },
    Upload { local_file: String },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrainingSpec {
    pub target: TrainingTarget,
    pub task: String,
    pub iterations: u32,
    pub num_envs: u32,
    pub seed: u64,
    pub save_interval: u32,
    /// The suffix of this run's directory; it must be unique per job.
    pub run_name: String,
    #[serde(default)]
    pub resume: Option<TrainingResume>,
}

impl TrainingSpec {
    /// Refuse a request before a process exists. Every field here reaches a
    /// command line, so the rule is stricter than "not empty".
    pub fn validate(&self) -> Result<()> {
        identifier("task", &self.task)?;
        identifier("run name", &self.run_name)?;
        positive("iterations", u64::from(self.iterations), 10_000_000)?;
        positive("environment count", u64::from(self.num_envs), 1_048_576)?;
        positive("save interval", u64::from(self.save_interval), 1_000_000)?;
        self.target.validate()?;
        match &self.resume {
            Some(TrainingResume::Run { run, checkpoint }) => {
                pattern("resume run", run)?;
                pattern("resume checkpoint", checkpoint)?;
            }
            Some(TrainingResume::File { path } | TrainingResume::Upload { local_file: path })
                if !Path::new(path).is_absolute() || !path.ends_with(".pt") =>
            {
                return Err(launch_error("resume needs an absolute .pt checkpoint path"));
            }
            _ => (),
        }
        Ok(())
    }

    pub fn command(&self) -> LaunchSpec {
        let mut args = self.train_args();
        match &self.target {
            TrainingTarget::Local { uv, root } => {
                let executable = project_entry(root, "train");
                let command = if uv == "uv" && executable.is_file() {
                    args.remove(0);
                    LaunchSpec::new(executable).args(args).cwd(root)
                } else {
                    LaunchSpec::new(uv.clone()).arg("run").args(args).cwd(root)
                };
                // The macOS runtime has no CUDA device; mjlab defaults to GPU 0.
                #[cfg(target_os = "macos")]
                let command = command.env("CUDA_VISIBLE_DEVICES", "");
                command
            }
            TrainingTarget::Ssh { host, root } => {
                let remote = format!(
                    "cd {} && uv run {}",
                    quote(root),
                    args.iter()
                        .map(|arg| quote(arg))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
                LaunchSpec::new("ssh")
                    .arg("-o")
                    .arg("BatchMode=yes")
                    .arg("-o")
                    .arg("ConnectTimeout=15")
                    .arg("--")
                    .arg(host)
                    .arg(remote)
            }
        }
    }

    fn train_args(&self) -> Vec<String> {
        let mut args = vec![
            "train".to_owned(),
            self.task.clone(),
            "--env.scene.num-envs".to_owned(),
            self.num_envs.to_string(),
            "--agent.max-iterations".to_owned(),
            self.iterations.to_string(),
            "--agent.save-interval".to_owned(),
            self.save_interval.to_string(),
            "--agent.seed".to_owned(),
            self.seed.to_string(),
            "--agent.experiment-name".to_owned(),
            EXPERIMENT.to_owned(),
            "--agent.run-name".to_owned(),
            self.run_name.clone(),
            "--agent.logger".to_owned(),
            "tensorboard".to_owned(),
        ];
        if let Some(TrainingResume::Run { run, checkpoint }) = &self.resume {
            args.extend([
                "--agent.resume".to_owned(),
                "True".to_owned(),
                "--agent.load-run".to_owned(),
                run.clone(),
                "--agent.load-checkpoint".to_owned(),
                checkpoint.clone(),
            ]);
        }
        if let Some(TrainingResume::File { path }) = &self.resume {
            args.extend(["--init-checkpoint".into(), path.clone()]);
        }
        args
    }
}

impl TrainingTarget {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Local { uv, root } => {
                if uv.trim().is_empty() {
                    return Err(launch_error("the uv executable is empty"));
                }
                if root.trim().is_empty() {
                    return Err(launch_error("the training repository root is empty"));
                }
            }
            Self::Ssh { host, root } => {
                host_name(host)?;
                if root.trim().is_empty() {
                    return Err(launch_error("the remote repository root is empty"));
                }
            }
        }
        Ok(())
    }
}

/// The task registry `uv run list-envs` prints, filtered to this robot.
///
/// The command prints a boxed table whose rows are `| n | Task-ID |`. Reading
/// it rather than hard-coding the list is the parity requirement — the
/// repository owns which tasks exist.
fn project_entry(root: &str, entry: &str) -> PathBuf {
    let exe = if cfg!(windows) {
        format!(".venv/Scripts/{entry}.exe")
    } else {
        format!(".venv/bin/{entry}")
    };
    Path::new(root).join(exe)
}

pub fn project_tasks(project: &Path) -> Result<Vec<String>> {
    let manifest = project.parent().map(|p| p.join("runtime.json"));
    if let Some(path) = manifest.filter(|path| path.is_file()) {
        let bytes = std::fs::read(path).map_err(|e| {
            studio_core::Error::with_code(studio_core::ErrorCode::WorkspaceRequest, e.to_string())
        })?;
        #[derive(serde::Deserialize)]
        struct Runtime {
            capabilities: Capabilities,
        }
        #[derive(serde::Deserialize)]
        struct Capabilities {
            tasks: Vec<String>,
        }
        let runtime: Runtime = serde_json::from_slice(&bytes).map_err(|e| {
            studio_core::Error::with_code(studio_core::ErrorCode::WorkspaceRequest, e.to_string())
        })?;
        Ok(runtime.capabilities.tasks)
    } else {
        list_tasks(&TrainingTarget::Local {
            root: project.to_string_lossy().into_owned(),
            uv: "uv".into(),
        })
    }
}

pub fn list_tasks(target: &TrainingTarget) -> Result<Vec<String>> {
    target.validate()?;
    let output = match target {
        TrainingTarget::Local { uv, root }
            if uv == "uv" && project_entry(root, "list-envs").is_file() =>
        {
            Command::new(project_entry(root, "list-envs"))
                .current_dir(root)
                .output()
        }
        TrainingTarget::Local { uv, root } => Command::new(uv)
            .args(["run", "list-envs"])
            .current_dir(root)
            .output(),
        TrainingTarget::Ssh { host, root } => Command::new("ssh")
            .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=15", "--", host])
            .arg(format!("cd {} && uv run list-envs", quote(root)))
            .output(),
    }
    .map_err(|error| launch_error(format!("running list-envs: {error}")))?;
    let tasks = parse_task_table(&String::from_utf8_lossy(&output.stdout));
    // mjlab's console entry point returns the number of rows as its exit code.
    let reported_count =
        !tasks.is_empty() && output.status.code() == Some((tasks.len() % 256) as i32);
    if !output.status.success() && !reported_count {
        return Err(launch_error(format!(
            "list-envs exited with {}",
            output.status
        )));
    }
    Ok(tasks
        .into_iter()
        .filter(|task| task.contains("MicroDuck") || task.contains("Wonderduck"))
        .collect())
}

/// Parse the table's task-id column, ignoring the header and separator rows.
pub fn parse_task_table(output: &str) -> Vec<String> {
    let mut tasks = Vec::new();
    for line in output.lines() {
        let cells: Vec<&str> = line.split('|').collect();
        if cells.len() < 4 {
            continue;
        }
        let index = cells[1].trim();
        let task = cells[2].trim();
        if !index.is_empty()
            && index.chars().all(|character| character.is_ascii_digit())
            && !task.is_empty()
            && !tasks.iter().any(|seen: &String| seen == task)
        {
            tasks.push(task.to_owned());
        }
    }
    tasks
}

/// What the most recent progress block in the log says.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrainingProgress {
    pub iteration: Option<u32>,
    pub total: Option<u32>,
    pub mean_reward: Option<f64>,
    pub mean_episode_length: Option<f64>,
    pub eta: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CurvePoint {
    pub iteration: u32,
    pub reward: f64,
}

/// Parse the last progress block of a job log.
pub fn parse_progress(text: &str) -> TrainingProgress {
    let mut progress = TrainingProgress::default();
    for line in text.lines() {
        let line = normalize(line);
        if let Some((iteration, total)) = learning_iteration(&line) {
            progress.iteration = Some(iteration);
            progress.total = Some(total);
            progress.mean_reward = None;
            progress.mean_episode_length = None;
            progress.eta = None;
        } else if let Some(reward) = labelled_number(&line, "Mean reward:") {
            progress.mean_reward = Some(reward);
        } else if let Some(length) = labelled_number(&line, "Mean episode length:") {
            progress.mean_episode_length = Some(length);
        } else if let Some(eta) = line
            .trim()
            .strip_prefix("ETA:")
            .map(str::trim)
            .filter(|eta| !eta.is_empty())
        {
            progress.eta = Some(eta.to_owned());
        }
    }
    progress
}

/// Pair each `Mean reward:` line with the iteration block it belongs to.
pub fn parse_curve(text: &str) -> Vec<CurvePoint> {
    let mut points: Vec<CurvePoint> = Vec::new();
    let mut iteration = None;
    for line in text.lines() {
        let line = normalize(line);
        if let Some((current, _)) = learning_iteration(&line) {
            iteration = Some(current);
        } else if let Some(reward) = labelled_number(&line, "Mean reward:")
            && let Some(iteration) = iteration
            && points
                .last()
                .is_none_or(|point| point.iteration != iteration)
        {
            points.push(CurvePoint { iteration, reward });
        }
    }
    points
}

/// The `<root>/logs/rsl_rl/studio` directory a target writes runs under.
fn runs_root(target: &TrainingTarget) -> String {
    match target {
        TrainingTarget::Local { root, .. } | TrainingTarget::Ssh { root, .. } => {
            format!("{root}/logs/rsl_rl/{EXPERIMENT}")
        }
    }
}

/// Enumerate real training artifacts under logs/rsl_rl/<experiment>/<run>.
pub fn project_checkpoints(project: &Path) -> Result<Vec<PathBuf>> {
    let logs = project.join("logs");
    let root = logs.join("rsl_rl");
    let directory = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
    if !directory(&logs) || !directory(&root) {
        return Err(job_error("logs/rsl_rl is missing or is a symbolic link"));
    }
    let dirs = |path: &Path| -> Result<Vec<PathBuf>> {
        std::fs::read_dir(path)
            .map_err(|e| job_error(e.to_string()))?
            .map(|entry| {
                entry
                    .map(|e| e.path())
                    .map_err(|e| job_error(e.to_string()))
            })
            .filter(|p| p.as_deref().map_or(true, directory))
            .collect()
    };
    let mut candidates = Vec::new();
    for experiment in dirs(&root)? {
        for run in dirs(&experiment)? {
            candidates.extend(
                entries_of(&run)
                    .into_iter()
                    .filter(|name| checkpoint_iteration(name).is_some())
                    .map(|name| run.join(name)),
            );
        }
    }
    candidates.sort();
    candidates.reverse();
    Ok(candidates)
}

/// The checkpoint iterations of the newest run directory ending in `run_name`.
pub fn list_checkpoints(target: &TrainingTarget, run_name: &str) -> Result<Vec<u32>> {
    let Some((_, entries)) = checkpoint_entries(target, run_name)? else {
        return Ok(Vec::new());
    };
    Ok(entries
        .iter()
        .filter_map(|entry| checkpoint_iteration(entry))
        .collect())
}

fn checkpoint_entries(
    target: &TrainingTarget,
    run_name: &str,
) -> Result<Option<(PathBuf, Vec<String>)>> {
    let root = runs_root(target);
    match target {
        TrainingTarget::Local { .. } => Ok(newest_run(Path::new(&root), run_name).map(|run| {
            let entries = entries_of(&run);
            (run, entries)
        })),
        TrainingTarget::Ssh { host, .. } => {
            host_name(host)?;
            let dirs = ssh_listing(host, &root, "-d")?;
            let Some(name) = newest_run_named(&dirs, run_name) else {
                return Ok(None);
            };
            let run = Path::new(&root).join(name);
            let entries = ssh_listing(host, &run.to_string_lossy(), "-f")?;
            Ok(Some((run, entries)))
        }
    }
}

/// Keeps a downloaded checkpoint alive until the model library finishes importing it.
pub struct TrainingCheckpoint {
    pub path: PathBuf,
    pub source: String,
    _temporary: Option<tempfile::TempDir>,
}

pub fn training_checkpoint(
    target: &TrainingTarget,
    run_name: &str,
    iteration: u32,
) -> Result<TrainingCheckpoint> {
    let (run, entries) = checkpoint_entries(target, run_name)?
        .ok_or_else(|| job_error("training run directory not found"))?;
    let mut matches = entries
        .into_iter()
        .filter(|name| checkpoint_iteration(name) == Some(iteration));
    let file = matches
        .next()
        .ok_or_else(|| job_error("checkpoint no longer exists"))?;
    if matches.next().is_some() {
        return Err(job_error("multiple checkpoint files have this iteration"));
    }
    let source = run.join(&file);
    match target {
        TrainingTarget::Local { .. } => Ok(TrainingCheckpoint {
            source: source.display().to_string(),
            path: source,
            _temporary: None,
        }),
        TrainingTarget::Ssh { host, .. } => {
            let temporary = tempfile::tempdir().map_err(|error| job_error(error.to_string()))?;
            let path = temporary.path().join(file);
            let output =
                std::fs::File::create(&path).map_err(|error| job_error(error.to_string()))?;
            let remote = quote(&source.to_string_lossy());
            let result = ssh_command(host)
                .arg(format!(
                    "test -f {remote} && test ! -L {remote} && cat < {remote}"
                ))
                .stdout(output)
                .output()
                .map_err(|error| job_error(error.to_string()))?;
            if !result.status.success() {
                return Err(job_error(format!(
                    "checkpoint transfer failed ({})",
                    result.status
                )));
            }
            Ok(TrainingCheckpoint {
                path,
                source: format!("{host}:{}", source.display()),
                _temporary: Some(temporary),
            })
        }
    }
}

fn newest_run(root: &Path, run_name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(root)
        .ok()?
        .map_while(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let name = newest_run_named(&entries, run_name)?;
    Some(root.join(name))
}

fn newest_run_named(entries: &[String], run_name: &str) -> Option<String> {
    entries
        .iter()
        .filter(|entry| {
            entry.ends_with(run_name)
                && entry.len() > run_name.len()
                && entry.as_bytes()[entry.len() - run_name.len() - 1] == b'_'
        })
        .max()
        .cloned()
}

fn entries_of(directory: &Path) -> Vec<String> {
    std::fs::read_dir(directory)
        .map(|entries| {
            entries
                .map_while(std::result::Result::ok)
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Place the selected local checkpoint in the target project's content-addressed cache.
fn stage_checkpoint(target: &TrainingTarget, file: &Path) -> Result<String> {
    let TrainingTarget::Ssh { host, root } = target else {
        return Err(job_error("checkpoint upload requires an SSH target"));
    };
    if !Path::new(root).is_absolute() {
        return Err(job_error("an absolute remote project path is required"));
    }
    let digest = crate::library::sha256_file(file)?;
    let cache = format!("{root}/.studio-checkpoints");
    let destination = format!("{cache}/{digest}.pt");
    let script = format!(
        r#"set -e; umask 077; mkdir -p {cache}; tmp=$(mktemp {template}); trap 'rm -f "$tmp"' EXIT; cat > "$tmp"; mv "$tmp" {dest}"#,
        cache = quote(&cache),
        template = quote(&format!("{cache}/.incoming.XXXXXXXX")),
        dest = quote(&destination)
    );
    let input = std::fs::File::open(file).map_err(|e| job_error(e.to_string()))?;
    let result = ssh_command(host)
        .arg(script)
        .stdin(input)
        .output()
        .map_err(|e| job_error(e.to_string()))?;
    if !result.status.success() {
        return Err(job_error(format!(
            "checkpoint upload failed ({})",
            result.status
        )));
    }
    Ok(destination)
}

fn ssh_command(host: &str) -> Command {
    let mut cmd = Command::new("ssh");
    cmd.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=15", "--", host]);
    cmd
}

fn ssh_listing(host: &str, directory: &str, file_test: &str) -> Result<Vec<String>> {
    let output = ssh_command(host)
        .arg(format!(r#"cd {} && for f in *; do if test {file_test} "$f" && test ! -L "$f"; then printf '%s\n' "$f"; fi; done"#, quote(directory)))
        .output()
        .map_err(|error| job_error(format!("listing {directory} over ssh: {error}")))?;
    if !output.status.success() {
        return Err(job_error(format!(
            "listing {directory} over ssh exited with {}",
            output.status
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

/// `model_25.pt` -> `25`; anything else is not a checkpoint.
fn checkpoint_iteration(entry: &str) -> Option<u32> {
    let number = entry.strip_prefix("model_")?.strip_suffix(".pt")?;
    number
        .bytes()
        .all(|digit| digit.is_ascii_digit())
        .then(|| number.parse().ok())
        .flatten()
}

/// One supervised training run.
pub struct TrainingJob {
    spec: TrainingSpec,
    supervisor: Supervisor,
    log_file: PathBuf,
}

impl TrainingJob {
    /// Prepare the run; nothing is spawned until [`start`](Self::start). The
    /// job directory holds the log the supervisor appends to.
    pub fn new(mut spec: TrainingSpec, job_dir: &Path) -> Result<Self> {
        spec.validate()?;
        if let Some(TrainingResume::Upload { local_file }) = &spec.resume {
            let remote = stage_checkpoint(&spec.target, Path::new(local_file))?;
            spec.resume = Some(TrainingResume::File { path: remote });
        }
        let log_file = job_dir.join("train.log");
        let config = SupervisorConfig {
            log_file: Some(log_file.clone()),
            max_restarts: 0,
            ..SupervisorConfig::default()
        };
        let supervisor = Supervisor::process(spec.command(), config)?;
        Ok(Self {
            spec,
            supervisor,
            log_file,
        })
    }

    pub fn spec(&self) -> &TrainingSpec {
        &self.spec
    }

    pub fn log_file(&self) -> &Path {
        &self.log_file
    }

    pub fn run_name(&self) -> &str {
        &self.spec.run_name
    }

    pub fn start(&mut self) -> Result<()> {
        info!(task = %self.spec.task, run = %self.spec.run_name, "starting training");
        self.supervisor.start()
    }

    pub fn stop(&mut self) -> Result<()> {
        self.supervisor.stop()
    }

    pub fn poll(&mut self) -> Result<Status> {
        self.supervisor.poll()
    }

    pub fn status(&self) -> Status {
        self.supervisor.status()
    }

    pub fn logs(&self) -> Vec<String> {
        self.supervisor.logs()
    }

    /// Read the newest slice of the log, capped so a long run stays cheap.
    pub fn log_tail(&self) -> String {
        tail(&self.log_file, LOG_TAIL_BYTES).unwrap_or_default()
    }

    pub fn progress(&self) -> TrainingProgress {
        parse_progress(&self.log_tail())
    }

    pub fn curve(&self) -> Vec<CurvePoint> {
        parse_curve(&self.log_tail())
    }

    pub fn checkpoints(&self) -> Result<Vec<u32>> {
        list_checkpoints(&self.spec.target, &self.spec.run_name)
    }
}

/// Read at most `max_bytes` from the end of a file. A log that does not exist
/// yet is empty, not an error: the supervisor creates it on first output.
pub fn tail(path: &Path, max_bytes: usize) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(String::new());
        }
        Err(error) => return Err(error),
    };
    let length = file.metadata()?.len();
    let start = length.saturating_sub(max_bytes as u64);
    let mut on_boundary = start == 0;
    if !on_boundary {
        file.seek(SeekFrom::Start(start - 1))?;
        let mut previous = [0u8; 1];
        file.read_exact(&mut previous)?;
        on_boundary = previous[0] == b'\n';
    }
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if !on_boundary && let Some(newline) = text.find('\n') {
        text.drain(..=newline);
    }
    Ok(text)
}

/// Strip SGR colour sequences from one rsl_rl line.
pub fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(character) = chars.next() {
        if character != '\u{1b}' {
            out.push(character);
            continue;
        }
        if chars.next() != Some('[') {
            continue;
        }
        for character in chars.by_ref() {
            if character.is_ascii_alphabetic() {
                break;
            }
        }
    }
    out
}

/// The log file stores `out`/`err` before every line; the parser wants the line.
fn normalize(line: &str) -> String {
    let line = strip_ansi(line);
    let line = line
        .strip_prefix("out ")
        .or_else(|| line.strip_prefix("err "))
        .unwrap_or(&line);
    line.to_owned()
}

fn learning_iteration(line: &str) -> Option<(u32, u32)> {
    let rest = line.trim().strip_prefix("Learning iteration ")?;
    let (iteration, total) = rest.split_once('/')?;
    Some((iteration.trim().parse().ok()?, total.trim().parse().ok()?))
}

fn labelled_number(line: &str, label: &str) -> Option<f64> {
    line.trim().strip_prefix(label)?.trim().parse().ok()
}

pub(crate) fn identifier(field: &str, value: &str) -> Result<()> {
    let valid = !value.is_empty()
        && value.len() <= 128
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        });
    if valid {
        Ok(())
    } else {
        Err(launch_error(format!(
            "the {field} may only contain letters, digits, '-', '_' and '.'"
        )))
    }
}

fn pattern(field: &str, value: &str) -> Result<()> {
    let valid = !value.is_empty()
        && value.len() <= 256
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | '*')
        });
    if valid {
        Ok(())
    } else {
        Err(launch_error(format!(
            "the {field} is not a plain run or file name"
        )))
    }
}

fn positive(field: &str, value: u64, maximum: u64) -> Result<()> {
    if (1..=maximum).contains(&value) {
        Ok(())
    } else {
        Err(launch_error(format!(
            "{field} must be between 1 and {maximum}"
        )))
    }
}

fn host_name(host: &str) -> Result<()> {
    let valid = !host.is_empty()
        && !host.starts_with('-')
        && host.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | '@' | ':')
        });
    if valid {
        Ok(())
    } else {
        Err(launch_error(
            "the ssh host must be a name or user@name, not an option",
        ))
    }
}

/// Quote one token for a POSIX remote shell.
pub(crate) fn quote(token: &str) -> String {
    format!("'{}'", token.replace('\'', "'\\''"))
}

fn launch_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::TrainingLaunch, message.into())
}

fn job_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::TrainingJob, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(target: TrainingTarget) -> TrainingSpec {
        TrainingSpec {
            target,
            task: "Mjlab-Velocity-Flat-MicroDuck".to_owned(),
            iterations: 300,
            num_envs: 4096,
            seed: 42,
            save_interval: 50,
            run_name: "studio-job-1".to_owned(),
            resume: None,
        }
    }

    fn local() -> TrainingTarget {
        TrainingTarget::Local {
            uv: "/usr/bin/uv".to_owned(),
            root: "/repo".to_owned(),
        }
    }

    #[test]
    fn a_valid_local_request_builds_the_documented_command() {
        let command = spec(local()).command();
        assert_eq!(command.program, PathBuf::from("/usr/bin/uv"));
        assert_eq!(command.cwd, Some(PathBuf::from("/repo")));
        assert_eq!(
            command.args,
            [
                "run",
                "train",
                "Mjlab-Velocity-Flat-MicroDuck",
                "--env.scene.num-envs",
                "4096",
                "--agent.max-iterations",
                "300",
                "--agent.save-interval",
                "50",
                "--agent.seed",
                "42",
                "--agent.experiment-name",
                "studio",
                "--agent.run-name",
                "studio-job-1",
                "--agent.logger",
                "tensorboard",
            ]
        );
    }

    #[test]
    fn a_resume_adds_the_load_flags() {
        let mut request = spec(local());
        request.resume = Some(TrainingResume::Run {
            run: ".*".to_owned(),
            checkpoint: "model_.*.pt".to_owned(),
        });
        let args = request.command().args;
        let tail = &args[args.len() - 6..];
        assert_eq!(
            tail,
            [
                "--agent.resume",
                "True",
                "--agent.load-run",
                ".*",
                "--agent.load-checkpoint",
                "model_.*.pt",
            ]
        );
    }

    #[test]
    fn ssh_targets_quote_every_remote_token() {
        let command = spec(TrainingTarget::Ssh {
            host: "duck@host".to_owned(),
            root: "/home/duck/my repo".to_owned(),
        })
        .command();
        assert_eq!(command.program, PathBuf::from("ssh"));
        assert_eq!(
            &command.args[..4],
            ["-o", "BatchMode=yes", "-o", "ConnectTimeout=15"]
        );
        assert_eq!(&command.args[4..6], ["--", "duck@host"]);
        let remote = &command.args[6];
        assert!(
            remote.starts_with("cd '/home/duck/my repo' && uv run 'train'"),
            "{remote}"
        );
        assert!(
            remote.contains("'--agent.run-name' 'studio-job-1'"),
            "{remote}"
        );
    }

    #[test]
    fn a_quote_in_a_path_cannot_escape_the_remote_shell() {
        assert_eq!(quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn invalid_requests_are_refused_before_a_process_exists() {
        let cases = [
            ("task", {
                let mut request = spec(local());
                request.task = "two words".to_owned();
                request
            }),
            ("run name", {
                let mut request = spec(local());
                request.run_name = "../escape".to_owned();
                request
            }),
            ("iterations", {
                let mut request = spec(local());
                request.iterations = 0;
                request
            }),
            ("environment count", {
                let mut request = spec(local());
                request.num_envs = 0;
                request
            }),
            ("ssh host", {
                let mut request = spec(TrainingTarget::Ssh {
                    host: "-oProxyCommand=boom".to_owned(),
                    root: "/repo".to_owned(),
                });
                request.task = "ok".to_owned();
                request
            }),
        ];
        for (needle, request) in cases {
            let error = request.validate().expect_err(needle);
            assert!(error.to_string().contains(needle), "{needle}: {error}");
        }
    }

    #[test]
    fn the_registry_table_is_read_from_the_task_column() {
        let output = "\
+----+---------------------------------------+
| #  | Task ID                               |
+----+---------------------------------------+
| 1  | Mjlab-BallKick-Flat-MicroDuck         |
| 2  | Mjlab-Cartpole-Balance                |
| 3  | Mjlab-Velocity-Flat-MicroDuck         |
+----+---------------------------------------+";
        assert_eq!(
            parse_task_table(output),
            [
                "Mjlab-BallKick-Flat-MicroDuck",
                "Mjlab-Cartpole-Balance",
                "Mjlab-Velocity-Flat-MicroDuck",
            ]
        );
        assert_eq!(parse_task_table("no table"), Vec::<String>::new());
    }

    #[test]
    fn progress_comes_from_the_last_block() {
        let log = "\
out \u{1b}[1m Learning iteration 1/300 \u{1b}[0m
out Mean reward: -3.25
out ETA: 01:00:00
err a warning
out \u{1b}[1m Learning iteration 2/300 \u{1b}[0m
out Mean reward: 1.50
out Mean episode length: 120.00
out ETA: 00:59:00";
        let progress = parse_progress(log);
        assert_eq!(progress.iteration, Some(2));
        assert_eq!(progress.total, Some(300));
        assert_eq!(progress.mean_reward, Some(1.5));
        assert_eq!(progress.mean_episode_length, Some(120.0));
        assert_eq!(progress.eta.as_deref(), Some("00:59:00"));
    }

    #[test]
    fn the_curve_pairs_each_reward_with_its_iteration() {
        let log = "\
Learning iteration 1/3
Mean reward: 1.0
Mean reward: 2.0
Learning iteration 2/3
Mean reward: 3.5";
        assert_eq!(
            parse_curve(log),
            [
                CurvePoint {
                    iteration: 1,
                    reward: 1.0
                },
                CurvePoint {
                    iteration: 2,
                    reward: 3.5
                },
            ]
        );
    }

    #[test]
    fn ansi_sequences_are_removed() {
        assert_eq!(
            strip_ansi("\u{1b}[1m Learning iteration 4/5 \u{1b}[0m"),
            " Learning iteration 4/5 "
        );
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[test]
    fn a_tail_keeps_whole_lines_from_the_end() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("train.log");
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        assert_eq!(tail(&path, 10).unwrap(), "two\nthree\n");
        // A cut that lands mid-line drops the partial first line.
        assert_eq!(tail(&path, 9).unwrap(), "three\n");
        assert_eq!(tail(&directory.path().join("absent"), 6).unwrap(), "");
    }

    #[test]
    fn checkpoints_are_read_from_the_newest_matching_run() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("logs/rsl_rl/studio");
        let older = root.join("2026-01-01_00-00-00_studio-job-1");
        let newer = root.join("2026-01-02_00-00-00_studio-job-1");
        let other = root.join("2026-01-03_00-00-00_studio-job-2");
        for run in [&older, &newer, &other] {
            std::fs::create_dir_all(run).unwrap();
        }
        std::fs::write(older.join("model_5.pt"), b"x").unwrap();
        std::fs::write(newer.join("model_100.pt"), b"x").unwrap();
        std::fs::write(newer.join("model_25.pt"), b"x").unwrap();
        std::fs::write(newer.join("params.yaml"), b"x").unwrap();
        std::fs::write(other.join("model_999.pt"), b"x").unwrap();
        let target = TrainingTarget::Local {
            uv: "uv".to_owned(),
            root: directory.path().to_string_lossy().into_owned(),
        };
        std::fs::write(newer.join("model_+12.pt"), b"x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(newer.join("model_25.pt"), newer.join("model_42.pt")).unwrap();
        let project_files = project_checkpoints(directory.path()).unwrap();
        assert_eq!(project_files.len(), 4);
        assert!(project_files.contains(&newer.join("model_100.pt")));
        let mut checkpoints = list_checkpoints(&target, "studio-job-1").unwrap();
        checkpoints.sort_unstable();
        assert_eq!(checkpoints, [25, 100]);
        assert_eq!(
            training_checkpoint(&target, "studio-job-1", 25)
                .unwrap()
                .path,
            newer.join("model_25.pt")
        );
        assert!(training_checkpoint(&target, "studio-job-1", 42).is_err());
        assert_eq!(
            list_checkpoints(&target, "absent").unwrap(),
            Vec::<u32>::new()
        );
    }

    #[cfg(unix)]
    #[test]
    fn remote_checkpoint_is_copied_from_the_selected_run() {
        use std::os::unix::fs::PermissionsExt;
        const CASE: &str = "STUDIO_CHECKPOINT_TRANSPORT_FIXTURE";
        if let Some(root) = std::env::var_os(CASE) {
            let root = PathBuf::from(root);
            let target = TrainingTarget::Ssh {
                host: "fixture".into(),
                root: root.display().to_string(),
            };
            let checkpoint = training_checkpoint(&target, "run", 3).unwrap();
            assert_eq!(std::fs::read(&checkpoint.path).unwrap(), b"remote weights");
            let remote = stage_checkpoint(&target, &checkpoint.path).unwrap();
            assert_eq!(std::fs::read(remote).unwrap(), b"remote weights");
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repo with ' quote");
        let run = root.join("logs/rsl_rl/studio/date_run");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("model_3.pt"), b"remote weights").unwrap();
        let ssh = directory.path().join("ssh");
        std::fs::write(
            &ssh,
            r#"#!/bin/sh
for arg do script=$arg; done
exec /bin/sh -c "$script"
"#,
        )
        .unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "training::tests::remote_checkpoint_is_copied_from_the_selected_run",
            ])
            .env(CASE, root)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", directory.path().display()),
            )
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// The registry parser against the real checkout, not a hand-written table.
    /// Ignored because CI has no `microduck_rl`; run it with
    /// `MICRODUCK_RL_ROOT=/path/to/microduck_rl cargo test -p studio-runtime -- --ignored`.
    #[test]
    #[ignore = "needs a microduck_rl checkout in MICRODUCK_RL_ROOT"]
    fn the_real_registry_lists_this_robot_tasks() {
        let root = std::env::var("MICRODUCK_RL_ROOT").expect("MICRODUCK_RL_ROOT is not set");
        let tasks = list_tasks(&TrainingTarget::Local {
            uv: "uv".to_owned(),
            root,
        })
        .unwrap();
        assert!(tasks.len() > 20, "only {} tasks", tasks.len());
        assert!(
            tasks
                .iter()
                .all(|task| task.contains("MicroDuck") || task.contains("Wonderduck"))
        );
        assert!(
            tasks
                .iter()
                .any(|task| task == "Mjlab-Velocity-Flat-MicroDuck")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_job_starts_streams_progress_and_stops() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let uv = directory.path().join("uv");
        std::fs::write(
            &uv,
            r#"#!/bin/sh
if [ "$2" = "list-envs" ]; then
  printf '| 1  | Mjlab-Velocity-Flat-MicroDuck |\n'
  exit 1
fi
printf '\033[1m Learning iteration 1/5 \033[0m\n'
printf 'Mean reward: 1.50\n'
sleep 30
"#,
        )
        .unwrap();
        std::fs::set_permissions(&uv, std::fs::Permissions::from_mode(0o755)).unwrap();

        let target = TrainingTarget::Local {
            uv: uv.to_string_lossy().into_owned(),
            root: directory.path().to_string_lossy().into_owned(),
        };
        assert_eq!(
            list_tasks(&target).unwrap(),
            ["Mjlab-Velocity-Flat-MicroDuck"]
        );

        let mut job = TrainingJob::new(spec(target), directory.path()).unwrap();
        job.start().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while job.progress().mean_reward.is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "no progress was logged"
            );
            job.poll().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(job.progress().iteration, Some(1));
        assert_eq!(job.progress().total, Some(5));
        job.stop().unwrap();
        assert_eq!(job.status(), Status::Stopped);
    }
}
