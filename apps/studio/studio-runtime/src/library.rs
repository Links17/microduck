//! The local model library: imported checkpoints and ONNX policies, with the
//! facts the Models and Deploy panels need to be honest about them.
//!
//! Manual imports register the resolved source path. Managed training transfers
//! and exports retain content-addressed copies. An ONNX import runs
//! `studio_core::model`'s static gate before the library accepts it; a `.pt`
//! checkpoint cannot be checked that way in Rust, and is recorded as a
//! checkpoint whose contract is unknown until it is exported.
//!
//! Export and publish run the repository's own commands, never a reimplementation:
//! `uv run scripts/export.py ... --checkpoint-file ...` and `uv run publish ...`.
//! Publishing uses whatever Hugging Face credentials the user's environment
//! already has (`hf auth login` or `HF_TOKEN`); the studio never asks for or
//! stores a token.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use studio_core::model;
use studio_core::util::time::unix_millis;
use studio_core::{Error, ErrorCode, Result};
use tracing::info;

use crate::supervisor::LaunchSpec;
use crate::training::{TrainingTarget, identifier, quote};

/// The gate already refuses anything larger; the library keeps the same cap.
pub(crate) const MAX_MODEL_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ModelKind {
    Checkpoint,
    Onnx,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ModelOrigin {
    Imported,
    Exported,
    Fetched,
}

/// The accepted policy contract, when the file was an ONNX graph.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelContract {
    pub name: String,
    pub observation: usize,
    pub action: usize,
    pub recurrent: bool,
    pub layers: Option<usize>,
    pub hidden: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelRecord {
    /// The first 16 hex digits of the SHA256.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub slot: Option<studio_core::domain::ModelSlot>,
    /// The stored file name inside the library directory.
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_path: Option<PathBuf>,
    pub kind: ModelKind,
    pub bytes: u64,
    pub sha256: String,
    pub imported_at: u64,
    pub origin: ModelOrigin,
    /// Where it came from: an absolute path, or a Hub repo.
    pub source: Option<String>,
    pub task: Option<String>,
    /// The Hub URL once published.
    pub published: Option<String>,
    pub contract: Option<ModelContract>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    pub target: TrainingTarget,
    pub task: String,
    /// The checkpoint path as the target machine sees it.
    pub checkpoint: String,
    #[serde(default)]
    pub wandb_run_path: Option<String>,
    #[serde(default)]
    pub save_path: Option<PathBuf>,
    /// A motion `.npz` for tracking tasks, as the target machine sees it.
    #[serde(default)]
    pub motion_file: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PublishKind {
    Episodic,
    Perpetual,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishRequest {
    /// The training repository root, where `uv run publish` runs.
    pub root: String,
    #[serde(default = "default_uv")]
    pub uv: String,
    pub id: String,
    /// `<user-or-org>/<repo>`, a Hub model repository.
    pub repo: String,
    pub kind: PublishKind,
    #[serde(default)]
    pub duration_s: Option<f64>,
}

fn default_uv() -> String {
    "uv".to_owned()
}

/// One directory of model files and their JSON records.
#[derive(Clone, Debug)]
pub struct Library {
    root: PathBuf,
}

impl Library {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The absolute path of a record's stored file.
    pub fn path(&self, record: &ModelRecord) -> PathBuf {
        record
            .linked_path
            .clone()
            .unwrap_or_else(|| self.root.join(&record.file))
    }

    fn write_lock(&self) -> Result<std::fs::File> {
        std::fs::create_dir_all(&self.root).map_err(|e| state_error(e.to_string()))?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(".models.lock"))
            .map_err(|e| state_error(e.to_string()))?;
        fs2::FileExt::lock_exclusive(&file).map_err(|e| state_error(e.to_string()))?;
        Ok(file)
    }

    /// Copy a file into the library after running the ONNX gate. Importing the
    /// same bytes again returns the existing record.
    pub fn import(&self, path: &Path) -> Result<ModelRecord> {
        self.import_as(path, ModelOrigin::Imported, None, None)
    }

    pub fn import_as(
        &self,
        path: &Path,
        origin: ModelOrigin,
        source: Option<String>,
        task: Option<String>,
    ) -> Result<ModelRecord> {
        let (kind, extension, bytes, contract) = inspect_file(path)?;
        let sha256 = sha256_file(path)?;
        let id = sha256[..16].to_owned();
        let _lock = self.write_lock()?;
        if let Ok(existing) = self.get(&id) {
            return self.attach_training_task(existing, source, task);
        }
        std::fs::create_dir_all(&self.root).map_err(|error| {
            state_error(format!(
                "creating the model library {}: {error}",
                self.root.display()
            ))
        })?;
        let file = format!("{id}.{extension}");
        let stored = self.root.join(&file);
        std::fs::copy(path, &stored).map_err(|error| {
            state_error(format!(
                "copying {} into the library: {error}",
                path.display()
            ))
        })?;
        let record = ModelRecord {
            id,
            name: display_name(path),
            slot: None,
            file,
            kind,
            linked_path: None,
            bytes,
            sha256,
            imported_at: now(),
            origin,
            source,
            task,
            published: None,
            contract,
        };
        if let Err(error) = self.persist(&record) {
            let _ = std::fs::remove_file(&stored);
            return Err(error);
        }
        info!(name = %record.name, kind = ?record.kind, "model imported");
        Ok(record)
    }

    fn attach_training_task(
        &self,
        mut record: ModelRecord,
        source: Option<String>,
        task: Option<String>,
    ) -> Result<ModelRecord> {
        let managed = studio_core::cloud::origin_job(source.as_deref()).is_some();
        if (record.kind == ModelKind::Checkpoint || managed)
            && record.task.is_none()
            && task.is_some()
        {
            record.task = task;
            record.source = record.source.or(source);
            self.persist(&record)?;
        }
        Ok(record)
    }
    pub fn get(&self, id: &str) -> Result<ModelRecord> {
        valid_id(id)?;
        read_record(&self.record_path(id))
    }

    /// Every record, newest first. A corrupt record is skipped, not fatal.
    pub fn list(&self) -> Result<Vec<ModelRecord>> {
        self.list_matching("")
    }

    /// Records whose name, file, task or publication contains `query`.
    pub fn list_matching(&self, query: &str) -> Result<Vec<ModelRecord>> {
        let entries = match std::fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(state_error(format!(
                    "reading the model library {}: {error}",
                    self.root.display()
                )));
            }
        };
        let needle = query.trim().to_lowercase();
        let mut records: Vec<ModelRecord> = entries
            .map_while(std::result::Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("json"))
            .filter_map(|path| read_record(&path).ok())
            .filter(|record| needle.is_empty() || matches(record, &needle))
            .collect();
        records.sort_by(|left, right| right.imported_at.cmp(&left.imported_at));
        Ok(records)
    }

    pub fn import_named(
        &self,
        path: &Path,
        name: Option<&str>,
        slot: Option<studio_core::domain::ModelSlot>,
    ) -> Result<ModelRecord> {
        let name = name.map(str::trim).filter(|s| !s.is_empty());
        if name.is_some_and(|s| s.chars().count() > 120) {
            return Err(request_error("a model name is at most 120 characters"));
        }
        let path = path.canonicalize().map_err(|e| invalid(path, e))?;
        let (kind, _, bytes, contract) = inspect_file(&path)?;
        let file = path
            .file_name()
            .and_then(|f| f.to_str())
            .ok_or_else(|| request_error("invalid filename"))?
            .to_owned();
        let digest = Sha256::digest(path.as_os_str().as_encoded_bytes());
        let record = ModelRecord {
            id: digest[..8]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            name: name.unwrap_or(&file).to_owned(),
            slot,
            file,
            linked_path: Some(path.clone()),
            kind,
            bytes,
            sha256: sha256_file(&path)?,
            imported_at: now(),
            origin: ModelOrigin::Imported,
            source: Some(path.to_string_lossy().into_owned()),
            task: None,
            published: None,
            contract,
        };
        std::fs::create_dir_all(&self.root).map_err(|e| state_error(e.to_string()))?;
        let staged =
            tempfile::NamedTempFile::new_in(&self.root).map_err(|e| state_error(e.to_string()))?;
        serde_json::to_writer_pretty(staged.as_file(), &record)
            .map_err(|e| state_error(e.to_string()))?;
        staged
            .persist_noclobber(self.record_path(&record.id))
            .map_err(|e| {
                if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                    request_error(
                        "this resolved path is already registered; the existing record was kept",
                    )
                } else {
                    state_error(e.to_string())
                }
            })?;
        Ok(record)
    }

    pub fn set_slot(&self, id: &str, slot: studio_core::domain::ModelSlot) -> Result<ModelRecord> {
        let _lock = self.write_lock()?;
        let mut record = self.get(id)?;
        record.slot = Some(slot);
        self.persist(&record)?;
        Ok(record)
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<ModelRecord> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 120 {
            return Err(request_error(
                "a model name is required and is at most 120 characters",
            ));
        }
        let _lock = self.write_lock()?;
        let mut record = self.get(id)?;
        record.name = name.to_owned();
        self.persist(&record)?;
        Ok(record)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let _lock = self.write_lock()?;
        let record = self.get(id)?;
        if record.linked_path.is_none() {
            let stored = studio_core::util::path::safe_join(&self.root, Path::new(&record.file))?;
            match std::fs::remove_file(stored) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(state_error(e.to_string())),
            }
        }
        std::fs::remove_file(self.record_path(id)).map_err(|e| state_error(e.to_string()))?;
        Ok(())
    }

    /// Export a checkpoint with the repository's own script, wherever it lives,
    /// then import the ONNX it produced.
    pub fn export(&self, request: &ExportRequest) -> Result<ModelRecord> {
        identifier("task", &request.task)?;
        let input = ExportInput::parse(&request.checkpoint, request.wandb_run_path.as_deref())?;
        let temporary = tempfile::Builder::new()
            .prefix("studio-export-")
            .tempdir()
            .map_err(|e| state_error(e.to_string()))?;
        let remote_name = format!(
            "{}.onnx",
            temporary
                .path()
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        );
        let filename = request
            .save_path
            .as_deref()
            .and_then(Path::file_name)
            .map(|n| n.to_owned())
            .unwrap_or_else(|| {
                std::ffi::OsString::from(format!(
                    "{}.onnx",
                    Path::new(input.value())
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("policy")
                ))
            });
        let local = temporary.path().join(filename);
        if let Some(destination) = &request.save_path {
            if !(destination.is_absolute()
                && destination
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("onnx")))
            {
                return Err(request_error("choose an absolute .onnx output path"));
            }
            if destination.exists() {
                return Err(request_error("the ONNX save location already exists"));
            }
        }
        let output = match &request.target {
            TrainingTarget::Local { .. } => local.to_string_lossy().into_owned(),
            TrainingTarget::Ssh { root, .. } => format!("{root}/.studio-export/{remote_name}"),
        };
        let spec = export_input_command(
            &request.target,
            &request.task,
            input,
            &output,
            request.motion_file.as_deref(),
        )?;
        run_once(&spec, ErrorCode::ModelExport)?;
        if let TrainingTarget::Ssh { host, .. } = &request.target {
            fetch_remote(host, &output, &local)?;
        }
        let pending_save = if let Some(destination) = &request.save_path {
            let parent = destination
                .parent()
                .ok_or_else(|| request_error("missing output directory"))?;
            let staged =
                tempfile::NamedTempFile::new_in(parent).map_err(|e| state_error(e.to_string()))?;
            std::fs::copy(&local, staged.path()).map_err(|e| state_error(e.to_string()))?;
            Some((staged, destination))
        } else {
            None
        };
        let record = self.import_as(
            &local,
            ModelOrigin::Exported,
            Some(format!("export:{}", input.value())),
            Some(request.task.clone()),
        )?;
        if let Some((staged, destination)) = pending_save {
            staged
                .persist_noclobber(destination)
                .map_err(|e| state_error(format!("saving {}: {e}", destination.display())))?;
        }
        Ok(record)
    }

    /// Publish a model to the Hub with `uv run publish`, and remember the URL.
    pub fn publish(&self, request: &PublishRequest) -> Result<ModelRecord> {
        let record = self.get(&request.id)?;
        let repo = valid_repo(&request.repo)?;
        if request.kind == PublishKind::Episodic
            && !request
                .duration_s
                .is_some_and(|value| value.is_finite() && value > 0.0)
        {
            return Err(request_error(
                "an episodic policy needs a positive duration",
            ));
        }
        let spec = publish_command(
            &request.root,
            &request.uv,
            &self.path(&record),
            repo,
            request.kind,
            request.duration_s,
        );
        let output = run_capture(&spec, ErrorCode::ModelPublish)?;
        let published = output
            .lines()
            .rev()
            .find(|line| line.contains("https://huggingface.co/"))
            .map(str::trim)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("https://huggingface.co/{repo}"));
        let _lock = self.write_lock()?;
        let mut record = self.get(&request.id)?;
        record.published = Some(published.clone());
        self.persist(&record)?;
        info!(repo = %repo, url = %published, "model published");
        Ok(record)
    }

    fn record_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.json"))
    }

    fn persist(&self, record: &ModelRecord) -> Result<()> {
        let path = self.record_path(&record.id);
        let temporary = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(record)
            .map_err(|error| state_error(format!("encoding the model record: {error}")))?;
        std::fs::write(&temporary, bytes)
            .map_err(|error| state_error(format!("writing {}: {error}", temporary.display())))?;
        std::fs::rename(&temporary, &path)
            .map_err(|error| state_error(format!("publishing {}: {error}", path.display())))
    }
}

/// Build the export command for a local or remote target. The remote form also
/// creates the output directory, because the export script will not.
pub fn export_command(
    target: &TrainingTarget,
    task: &str,
    checkpoint: &str,
    output: &str,
    motion_file: Option<&str>,
) -> Result<LaunchSpec> {
    export_input_command(
        target,
        task,
        ExportInput::parse(checkpoint, None)?,
        output,
        motion_file,
    )
}

#[derive(Clone, Copy)]
enum ExportInput<'a> {
    File(&'a str),
    Wandb(&'a str),
}
impl<'a> ExportInput<'a> {
    fn parse(path: &'a str, run: Option<&'a str>) -> Result<Self> {
        match (path.trim(), run.map(str::trim).filter(|r| !r.is_empty())) {
            ("", Some(run))
                if run.split('/').count() == 3
                    && run.split('/').all(|s| {
                        !s.is_empty()
                            && s.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                    }) =>
            {
                Ok(Self::Wandb(run))
            }
            (path, None) if !path.is_empty() => Ok(Self::File(path)),
            _ => Err(request_error(
                "choose a checkpoint file or one W&B entity/project/run",
            )),
        }
    }
    fn flag(self) -> &'static str {
        match self {
            Self::File(_) => "--checkpoint-file",
            Self::Wandb(_) => "--wandb-run-path",
        }
    }
    fn value(self) -> &'a str {
        match self {
            Self::File(v) | Self::Wandb(v) => v,
        }
    }
}

fn export_input_command(
    target: &TrainingTarget,
    task: &str,
    input: ExportInput<'_>,
    output: &str,
    motion_file: Option<&str>,
) -> Result<LaunchSpec> {
    identifier("task", task)?;
    if output.trim().is_empty() {
        return Err(request_error(
            "a checkpoint and an output path are required",
        ));
    }
    match target {
        TrainingTarget::Local { uv, root } => {
            let mut args: Vec<String> = [
                "run".to_owned(),
                "scripts/export.py".to_owned(),
                task.to_owned(),
                input.flag().to_owned(),
                input.value().to_owned(),
                "--onnx-file".to_owned(),
                output.to_owned(),
            ]
            .into();
            if let Some(motion_file) = motion_file.filter(|path| !path.trim().is_empty()) {
                args.push("--motion-file".to_owned());
                args.push(motion_file.to_owned());
            }
            let interpreter = Path::new(root).join(if cfg!(windows) {
                ".venv/Scripts/python.exe"
            } else {
                ".venv/bin/python"
            });
            if uv == "uv" && interpreter.is_file() {
                args.remove(0); // Invoke the installed project interpreter directly.
                args.extend(["--num-envs".into(), "1".into()]);
                return Ok(LaunchSpec::new(interpreter).args(args).cwd(root));
            }
            Ok(LaunchSpec::new(uv.clone()).args(args).cwd(root))
        }
        TrainingTarget::Ssh { host, root } => {
            let mut tokens = vec![
                "scripts/export.py",
                task,
                input.flag(),
                input.value(),
                "--onnx-file",
                output,
            ];
            if let Some(motion_file) = motion_file.filter(|path| !path.trim().is_empty()) {
                tokens.push("--motion-file");
                tokens.push(motion_file);
            }
            let remote = format!(
                "mkdir -p {dir} && cd {root} && uv run {args}",
                dir = quote(&format!("{root}/.studio-export")),
                root = quote(root),
                args = tokens
                    .iter()
                    .map(|token| quote(token))
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            Ok(LaunchSpec::new("ssh")
                .args(crate::training_ssh::args(host))
                .arg(remote))
        }
    }
}

/// Build the publish command. Publishing always runs on this machine, where
/// the user's Hugging Face credentials live.
pub fn publish_command(
    root: &str,
    uv: &str,
    onnx: &Path,
    repo: &str,
    kind: PublishKind,
    duration_s: Option<f64>,
) -> LaunchSpec {
    let mut args = vec![
        "run".to_owned(),
        "publish".to_owned(),
        "--onnx".to_owned(),
        onnx.to_string_lossy().into_owned(),
        "--repo".to_owned(),
        repo.to_owned(),
        "--kind".to_owned(),
        match kind {
            PublishKind::Episodic => "episodic".to_owned(),
            PublishKind::Perpetual => "perpetual".to_owned(),
        },
    ];
    if let Some(duration) = duration_s.filter(|_| kind == PublishKind::Episodic) {
        args.push("--duration-s".to_owned());
        args.push(duration.to_string());
    }
    LaunchSpec::new(uv.to_owned()).args(args).cwd(root)
}

fn matches(record: &ModelRecord, needle: &str) -> bool {
    record.name.to_lowercase().contains(needle)
        || record.file.to_lowercase().contains(needle)
        || record
            .task
            .as_deref()
            .is_some_and(|task| task.to_lowercase().contains(needle))
        || record
            .published
            .as_deref()
            .is_some_and(|url| url.to_lowercase().contains(needle))
}

fn inspect_file(path: &Path) -> Result<(ModelKind, &'static str, u64, Option<ModelContract>)> {
    let (kind, extension) = kind_of(path)?;
    let metadata = std::fs::metadata(path).map_err(|error| invalid(path, error))?;
    if !metadata.is_file() {
        return Err(invalid(path, "not a file"));
    }
    if kind == ModelKind::Onnx && metadata.len() > MAX_MODEL_BYTES {
        return Err(Error::with_code(
            ErrorCode::ModelInvalid,
            format!(
                "{} is {} bytes; the policy gate reads at most {MAX_MODEL_BYTES}",
                path.display(),
                metadata.len()
            ),
        ));
    }
    let contract = match kind {
        ModelKind::Onnx => Some(contract_of(path)?),
        ModelKind::Checkpoint => None,
    };
    Ok((kind, extension, metadata.len(), contract))
}

fn kind_of(path: &Path) -> Result<(ModelKind, &'static str)> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_lowercase);
    match extension.as_deref() {
        Some("onnx") => Ok((ModelKind::Onnx, "onnx")),
        Some("pt") => Ok((ModelKind::Checkpoint, "pt")),
        _ => Err(Error::with_code(
            ErrorCode::ModelInvalid,
            format!(
                "{} is neither an ONNX policy nor a .pt checkpoint",
                path.display()
            ),
        )),
    }
}

fn contract_of(path: &Path) -> Result<ModelContract> {
    let bytes = std::fs::read(path).map_err(|error| invalid(path, error))?;
    let parsed = model::parse(&bytes)?;
    let shape = model::check(&parsed)?;
    Ok(ModelContract {
        name: shape.contract.name.to_owned(),
        observation: shape.contract.observation,
        action: shape.contract.action,
        recurrent: shape.recurrent,
        layers: shape.state.map(|state| state.layers),
        hidden: shape.state.map(|state| state.hidden),
    })
}

fn display_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|value| value.to_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("model")
        .to_owned()
}

pub fn download_official_policy(
    slot: studio_core::domain::ModelSlot,
) -> Result<(tempfile::TempDir, PathBuf)> {
    let file = [
        "velocity.onnx",
        "stand.onnx",
        "sitstand.onnx",
        "ground_pick.onnx",
        "ball_kick_left.onnx",
        "ball_kick_right.onnx",
    ][slot.index()];
    let url = format!("https://wonderrl.hiwonder.com.cn/download/WonderDuck/{file}");
    let directory = tempfile::tempdir()?;
    let path = directory.path().join(file);
    let response = ureq::get(&url)
        .timeout(std::time::Duration::from_secs(60))
        .call()
        .map_err(|e| {
            Error::with_code(ErrorCode::RuntimeInstall, format!("官方模型下载失败：{e}"))
        })?;
    let mut output = std::fs::File::create(&path)?;
    let limit = 64 * 1024 * 1024;
    let size = std::io::copy(&mut response.into_reader().take(limit + 1), &mut output)?;
    if size > limit {
        return Err(invalid(&path, "official policy exceeds 64 MiB"));
    }
    Ok((directory, path))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path).map_err(|error| invalid(path, error))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| invalid(path, error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn read_record(path: &Path) -> Result<ModelRecord> {
    let bytes = std::fs::read(path)
        .map_err(|error| state_error(format!("reading {}: {error}", path.display())))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| state_error(format!("parsing {}: {error}", path.display())))
}

fn valid_id(id: &str) -> Result<()> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-');
    if valid {
        Ok(())
    } else {
        Err(request_error("not a model id"))
    }
}

fn valid_repo(repo: &str) -> Result<&str> {
    let repo = repo.trim();
    let valid = repo.split_once('/').is_some_and(|(owner, name)| {
        !owner.is_empty()
            && !name.is_empty()
            && !name.contains('/')
            && owner.chars().chain(name.chars()).all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
            })
    });
    if valid {
        Ok(repo)
    } else {
        Err(request_error("a Hub repository is <user-or-org>/<name>"))
    }
}

/// Run one command to completion, keeping the tail of its output on failure.
fn run_once(spec: &LaunchSpec, code: ErrorCode) -> Result<()> {
    run_capture(spec, code).map(|_| ())
}

fn run_capture(spec: &LaunchSpec, code: ErrorCode) -> Result<String> {
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .envs(spec.env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null());
    if let Some(cwd) = &spec.cwd {
        command.current_dir(cwd);
    }
    let output = command.output().map_err(|error| {
        Error::with_code(code, format!("running {}: {error}", spec.program.display()))
    })?;
    if !output.status.success() {
        return Err(Error::with_code(
            code,
            format!(
                "{} exited with {}: {}",
                spec.program.display(),
                output.status,
                tail_of(&String::from_utf8_lossy(&output.stderr))
            ),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn tail_of(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().rev().take(6).collect();
    lines.reverse();
    lines.join("\n")
}

/// Read a remote file with `ssh cat`, quoting the path for the remote shell.
fn fetch_remote(host: &str, remote: &str, local: &Path) -> Result<()> {
    let output = Command::new("ssh")
        .args(crate::training_ssh::args(host))
        .arg(format!("cat {}", quote(remote)))
        .output()
        .map_err(|error| {
            Error::with_code(
                ErrorCode::ModelExport,
                format!("reading {remote} over ssh: {error}"),
            )
        })?;
    if !output.status.success() {
        return Err(Error::with_code(
            ErrorCode::ModelExport,
            format!(
                "reading {remote} over ssh exited with {}: {}",
                output.status,
                tail_of(&String::from_utf8_lossy(&output.stderr))
            ),
        ));
    }
    std::fs::write(local, output.stdout).map_err(|error| {
        Error::with_code(
            ErrorCode::ModelExport,
            format!("writing {}: {error}", local.display()),
        )
    })
}

fn now() -> u64 {
    u64::try_from(unix_millis()).unwrap_or(u64::MAX)
}

fn invalid(path: &Path, error: impl std::fmt::Display) -> Error {
    Error::with_code(
        ErrorCode::ModelInvalid,
        format!("reading {}: {error}", path.display()),
    )
}

fn request_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::WorkspaceRequest, message.into())
}

fn state_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::WorkspaceState, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../../duck-control/tests/fixtures/{name}"))
    }

    fn library() -> (tempfile::TempDir, Library) {
        let directory = tempfile::tempdir().unwrap();
        let library = Library::new(directory.path().join("models"));
        (directory, library)
    }

    #[test]
    fn an_onnx_import_records_its_contract_and_hash() {
        let (_directory, library) = library();
        let record = library.import(&fixture("feedforward.onnx")).unwrap();
        assert_eq!(record.kind, ModelKind::Onnx);
        assert_eq!(record.sha256.len(), 64);
        assert_eq!(record.id, record.sha256[..16]);
        assert_eq!(record.name, "feedforward");
        assert_eq!(record.origin, ModelOrigin::Imported);
        assert!(library.path(&record).exists());
        let contract = record.contract.unwrap();
        assert_eq!((contract.observation, contract.action), (61, 14));
        assert_eq!(contract.name, "legacy");
    }

    #[test]
    fn importing_the_same_bytes_again_returns_one_record() {
        let (_directory, library) = library();
        let first = library.import(&fixture("feedforward.onnx")).unwrap();
        let again = library
            .import_as(
                &fixture("feedforward.onnx"),
                ModelOrigin::Exported,
                Some("elsewhere".to_owned()),
                Some("task".to_owned()),
            )
            .unwrap();
        assert_eq!(first.id, again.id);
        assert_eq!(again.origin, ModelOrigin::Imported);
        assert_eq!(library.list().unwrap().len(), 1);
    }

    #[test]
    fn cloud_delivery_enriches_a_previously_imported_policy() {
        let (_directory, library) = library();
        let file = fixture("feedforward.onnx");
        let previous = library.import(&file).unwrap();
        let job = "SenseCraft GPU 0123456789abcdef0123456789abcdef";
        let fetched = library
            .import_as(
                &file,
                ModelOrigin::Fetched,
                Some(job.into()),
                Some("Studio-RollStandWalk-Alpha-v1".into()),
            )
            .unwrap();
        assert_eq!(fetched.id, previous.id);
        assert_eq!(
            fetched.task.as_deref(),
            Some("Studio-RollStandWalk-Alpha-v1")
        );
        assert_eq!(fetched.source.as_deref(), Some(job));
    }

    #[test]
    fn a_training_import_attaches_a_missing_task_to_an_existing_checkpoint() {
        let (directory, library) = library();
        let checkpoint = directory.path().join("model_3.pt");
        std::fs::write(&checkpoint, b"weights").unwrap();
        let original = library.import(&checkpoint).unwrap();
        let record = library
            .import_as(
                &checkpoint,
                ModelOrigin::Imported,
                Some("training path".into()),
                Some("task-A".into()),
            )
            .unwrap();
        assert_eq!(record.id, original.id);
        assert_eq!(
            library.get(&record.id).unwrap().task.as_deref(),
            Some("task-A")
        );
        let retried = library
            .import_as(
                &checkpoint,
                ModelOrigin::Imported,
                None,
                Some("task-B".into()),
            )
            .unwrap();
        assert_eq!(retried.task, record.task);
    }

    #[test]
    fn a_checkpoint_is_accepted_without_a_contract() {
        let (directory, library) = library();
        let checkpoint = directory.path().join("model_300.pt");
        std::fs::write(&checkpoint, b"not really a torch file").unwrap();
        let record = library.import(&checkpoint).unwrap();
        assert_eq!(record.kind, ModelKind::Checkpoint);
        assert!(record.contract.is_none());
        assert_eq!(record.name, "model_300");
    }

    #[test]
    fn an_unsupported_file_is_refused() {
        let (directory, library) = library();
        let path = directory.path().join("notes.txt");
        std::fs::write(&path, b"x").unwrap();
        let error = library.import(&path).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ModelInvalid);
    }

    #[test]
    fn a_bad_onnx_is_refused_by_the_gate() {
        let (_directory, library) = library();
        let error = library.import(&fixture("bad_width.onnx")).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ModelInvalid);
        assert!(library.list().unwrap().is_empty());
    }

    #[test]
    fn rename_search_and_delete_change_the_library() {
        let (_directory, library) = library();
        let record = library.import(&fixture("feedforward.onnx")).unwrap();
        let renamed = library.rename(&record.id, "walk v1").unwrap();
        assert_eq!(renamed.name, "walk v1");
        assert_eq!(library.list_matching("walk").unwrap().len(), 1);
        assert_eq!(library.list_matching("nothing").unwrap().len(), 0);
        library.delete(&record.id).unwrap();
        assert!(library.list().unwrap().is_empty());
        assert!(!library.path(&record).exists());
    }

    #[test]
    fn registering_paths_keeps_equal_files_separate_and_never_removes_the_source() {
        let (dir, library) = library();
        let a = dir.path().join("a.pt");
        let b = dir.path().join("b.pt");
        std::fs::write(&a, b"weights").unwrap();
        std::fs::copy(&a, &b).unwrap();
        let first = library.import_named(&a, None, None).unwrap();
        assert!(library.import_named(&a, Some("overwrite"), None).is_err());
        assert_eq!(library.get(&first.id).unwrap().name, "a.pt");
        let second = library.import_named(&b, None, None).unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(library.path(&first), a.canonicalize().unwrap());
        library.delete(&first.id).unwrap();
        assert_eq!(std::fs::read(a).unwrap(), b"weights");
        assert_eq!(library.list().unwrap().len(), 1);
    }

    #[test]
    fn import_records_the_selected_slot_and_name_and_reads_legacy_models() {
        use studio_core::domain::ModelSlot;
        let (_dir, library) = library();
        let record = library
            .import_named(
                &fixture("feedforward.onnx"),
                Some("  Kick  "),
                Some(ModelSlot::KickRight),
            )
            .unwrap();
        let stored = library.get(&record.id).unwrap();
        assert_eq!(stored.name, "Kick");
        assert_eq!(stored.slot, Some(ModelSlot::KickRight));
        let path = library.record_path(&record.id);
        let mut old: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        old.as_object_mut().unwrap().remove("slot");
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(library.get(&record.id).unwrap().slot, None);
    }

    #[test]
    fn a_model_id_cannot_name_a_path() {
        let (_directory, library) = library();
        assert_eq!(
            library.get("../secret").unwrap_err().code(),
            ErrorCode::WorkspaceRequest
        );
    }

    #[test]
    fn the_export_command_names_the_checkpoint_and_output() {
        let spec = export_command(
            &TrainingTarget::Local {
                uv: "uv".to_owned(),
                root: "/repo".to_owned(),
            },
            "Mjlab-Velocity-Flat-MicroDuck",
            "/repo/logs/model_300.pt",
            "/tmp/out.onnx",
            None,
        )
        .unwrap();
        assert_eq!(spec.program, PathBuf::from("uv"));
        assert_eq!(spec.cwd, Some(PathBuf::from("/repo")));
        assert_eq!(&spec.args[..2], ["run", "scripts/export.py"]);
        assert!(spec.args.contains(&"--checkpoint-file".to_owned()));
        assert!(spec.args.contains(&"/tmp/out.onnx".to_owned()));
    }

    #[test]
    fn a_tracking_export_names_the_motion_file() {
        let spec = export_command(
            &TrainingTarget::Local {
                uv: "uv".to_owned(),
                root: "/repo".to_owned(),
            },
            "tracking",
            "/repo/logs/model_300.pt",
            "/tmp/out.onnx",
            Some("/repo/motion.npz"),
        )
        .unwrap();
        assert!(spec.args.contains(&"--motion-file".to_owned()));
        assert!(spec.args.contains(&"/repo/motion.npz".to_owned()));
    }

    #[test]
    fn a_remote_export_quotes_every_path_and_creates_the_output_directory() {
        let spec = export_command(
            &TrainingTarget::Ssh {
                host: "duck@host".to_owned(),
                root: "/home/duck/repo".to_owned(),
            },
            "task",
            "/home/duck/repo/model_1.pt",
            "/home/duck/repo/.studio-export/x.onnx",
            None,
        )
        .unwrap();
        assert_eq!(spec.program, PathBuf::from("ssh"));
        let remote = spec.args.last().unwrap();
        assert!(
            remote.starts_with("mkdir -p '/home/duck/repo/.studio-export' && cd '/home/duck/repo'"),
            "{remote}"
        );
        assert!(
            remote.contains("'--checkpoint-file' '/home/duck/repo/model_1.pt'"),
            "{remote}"
        );
    }

    #[test]
    fn the_publish_command_carries_the_kind_and_duration() {
        let spec = publish_command(
            "/repo",
            "uv",
            Path::new("/lib/a.onnx"),
            "me/microduck-bow",
            PublishKind::Episodic,
            Some(4.0),
        );
        assert_eq!(spec.cwd, Some(PathBuf::from("/repo")));
        assert!(
            spec.args
                .windows(2)
                .any(|pair| pair == ["--kind", "episodic"])
        );
        assert!(
            spec.args
                .windows(2)
                .any(|pair| pair == ["--duration-s", "4"])
        );
        let perpetual = publish_command(
            "/repo",
            "uv",
            Path::new("/lib/a.onnx"),
            "me/microduck-hold",
            PublishKind::Perpetual,
            Some(4.0),
        );
        assert!(!perpetual.args.iter().any(|arg| arg == "--duration-s"));
    }

    #[test]
    fn a_repo_must_be_owner_and_name() {
        assert_eq!(valid_repo("me/duck").unwrap(), "me/duck");
        for bad in ["duck", "me/", "/duck", "a/b/c", "me/du ck"] {
            assert!(valid_repo(bad).is_err(), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_export_runs_the_script_and_imports_its_output() {
        use std::os::unix::fs::PermissionsExt;

        let (directory, library) = library();
        let source = fixture("feedforward.onnx");
        let uv = directory.path().join("uv");
        std::fs::write(
            &uv,
            format!(
                r#"#!/bin/sh
out=""
prev=""
for arg in "$@"; do
  if [ "$prev" = "--onnx-file" ]; then out="$arg"; fi
  prev="$arg"
done
cp "{source}" "$out"
"#,
                source = source.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&uv, std::fs::Permissions::from_mode(0o755)).unwrap();
        let request = ExportRequest {
            target: TrainingTarget::Local {
                uv: uv.to_string_lossy().into_owned(),
                root: directory.path().to_string_lossy().into_owned(),
            },
            task: "Mjlab-Velocity-Flat-MicroDuck".to_owned(),
            checkpoint: "/repo/model_300.pt".to_owned(),
            wandb_run_path: None,
            save_path: Some(directory.path().join("saved.onnx")),
            motion_file: None,
        };
        // A registration failure after export must leave the chosen path retryable.
        std::fs::write(library.root(), b"blocked").unwrap();
        assert!(library.export(&request).is_err());
        assert!(!request.save_path.as_ref().unwrap().exists());
        std::fs::remove_file(library.root()).unwrap();
        let record = library.export(&request).unwrap();
        assert_eq!(
            std::fs::read(directory.path().join("saved.onnx")).unwrap(),
            std::fs::read(source).unwrap()
        );
        assert_eq!(record.origin, ModelOrigin::Exported);
        assert_eq!(
            record.task.as_deref(),
            Some("Mjlab-Velocity-Flat-MicroDuck")
        );
        assert!(record.source.unwrap().starts_with("export:"));
        assert_eq!(record.contract.unwrap().observation, 61);
    }

    #[test]
    fn wandb_export_uses_a_run_in_an_empty_library() {
        let (_dir, library) = library();
        let request: ExportRequest = serde_json::from_value(serde_json::json!({
            "target":{"kind":"local","uv":"/missing-uv","root":"/tmp"},
            "task":"walk","checkpoint":"","wandbRunPath":"team/project/id"
        }))
        .unwrap();
        assert_eq!(
            library.export(&request).unwrap_err().code(),
            ErrorCode::ModelExport
        );
    }

    #[test]
    #[ignore = "needs STUDIO_EXPORT_PROJECT, STUDIO_EXPORT_CHECKPOINT, STUDIO_EXPORT_TASK and STUDIO_EXPORT_OUTPUT"]
    fn a_real_training_checkpoint_exports_from_the_stored_copy() {
        let (_dir, library) = library();
        let checkpoint = PathBuf::from(std::env::var_os("STUDIO_EXPORT_CHECKPOINT").unwrap());
        let stored = library.import(&checkpoint).unwrap();
        let output = PathBuf::from(std::env::var_os("STUDIO_EXPORT_OUTPUT").unwrap());
        let record = library
            .export(&ExportRequest {
                target: TrainingTarget::Local {
                    uv: "uv".into(),
                    root: std::env::var("STUDIO_EXPORT_PROJECT").unwrap(),
                },
                task: std::env::var("STUDIO_EXPORT_TASK").unwrap(),
                checkpoint: library.path(&stored).to_string_lossy().into_owned(),
                save_path: Some(output.clone()),
                wandb_run_path: None,
                motion_file: None,
            })
            .unwrap();
        assert_eq!(record.kind, ModelKind::Onnx);
        assert_eq!(sha256_file(&output).unwrap(), record.sha256);
    }

    #[cfg(unix)]
    #[test]
    fn a_publish_records_the_hub_url() {
        use std::os::unix::fs::PermissionsExt;

        let (directory, library) = library();
        let record = library.import(&fixture("feedforward.onnx")).unwrap();
        let uv = directory.path().join("uv");
        std::fs::write(
            &uv,
            "#!/bin/sh\nprintf 'https://huggingface.co/me/microduck-bow/tree/main\\n'\n",
        )
        .unwrap();
        std::fs::set_permissions(&uv, std::fs::Permissions::from_mode(0o755)).unwrap();
        let published = library
            .publish(&PublishRequest {
                root: directory.path().to_string_lossy().into_owned(),
                uv: uv.to_string_lossy().into_owned(),
                id: record.id.clone(),
                repo: "me/microduck-bow".to_owned(),
                kind: PublishKind::Perpetual,
                duration_s: None,
            })
            .unwrap();
        assert_eq!(
            published.published.as_deref(),
            Some("https://huggingface.co/me/microduck-bow/tree/main")
        );
        assert_eq!(
            library.get(&record.id).unwrap().published,
            published.published
        );
    }

    #[test]
    fn an_episodic_publish_needs_a_positive_duration() {
        let (directory, library) = library();
        let record = library.import(&fixture("feedforward.onnx")).unwrap();
        let error = library
            .publish(&PublishRequest {
                root: directory.path().to_string_lossy().into_owned(),
                uv: "uv".to_owned(),
                id: record.id,
                repo: "me/microduck-bow".to_owned(),
                kind: PublishKind::Episodic,
                duration_s: Some(0.0),
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::WorkspaceRequest);
    }
}
