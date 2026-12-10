//! Local export runtime distributed for Apple Silicon. Verify the pinned
//! package before extraction. Build the venv at its final absolute path.
use fs2::FileExt;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use studio_core::{Error, ErrorCode, Result};

const PACKAGE: &str = "https://wonder-hub.oss-cn-shenzhen.aliyuncs.com/wonderrl/runtimes/20261115.1/macos-arm64-cpu.tar.gz";
const SIZE: u64 = 1_640_322_006;
const SHA: &str = "e3f5dcbcaeecbb45a48f447e157cdd1ce5cacd2c2dd9417608beef3de40b30e3";

fn failure(error: impl ToString) -> Error {
    Error::with_code(ErrorCode::RuntimeInstall, error.to_string())
}

fn run(command: &mut Command) -> Result<()> {
    let output = command.output().map_err(failure)?;
    if output.status.success() {
        return Ok(());
    }
    Err(failure(String::from_utf8_lossy(&output.stderr).trim()))
}

pub fn ready(location: &Path) -> Option<PathBuf> {
    let name: String =
        serde_json::from_slice(&fs::read(location.join("studio-export-runtime.json")).ok()?)
            .ok()?;
    if !name.starts_with("wonderduck-") || Path::new(&name).components().count() != 1 {
        return None;
    }
    let project = location.canonicalize().ok()?.join(name).join("project");
    project
        .join(".venv/bin/python")
        .is_file()
        .then_some(project)
}

#[derive(Default)]
pub struct Download {
    pause: std::sync::atomic::AtomicBool,
    percent: std::sync::atomic::AtomicU8,
}

impl Download {
    pub fn pause(&self) {
        self.pause.store(true, std::sync::atomic::Ordering::Release);
    }
    pub fn progress(&self) -> Option<u8> {
        let n = self.percent.load(std::sync::atomic::Ordering::Acquire);
        (n <= 100).then_some(n)
    }

    fn fetch(&self, archive: &Path) -> Result<bool> {
        use std::sync::atomic::Ordering::{Acquire, Release};
        self.pause.store(false, Release);
        let bytes = || fs::metadata(archive).map(|m| m.len()).unwrap_or_default();
        if bytes() != SIZE {
            let diagnostics = tempfile::tempfile().map_err(failure)?;
            let mut child = Command::new("/usr/bin/curl")
                .args([
                    "--fail",
                    "--silent",
                    "--show-error",
                    "--location",
                    "--proto",
                    "=https",
                    "--retry",
                    "2",
                    "--connect-timeout",
                    "20",
                    "--continue-at",
                    "-",
                    "--output",
                ])
                .arg(archive)
                .arg(PACKAGE)
                .stderr(diagnostics.try_clone().map_err(failure)?)
                .spawn()
                .map_err(failure)?;
            loop {
                self.percent
                    .store((bytes().saturating_mul(100) / SIZE).min(100) as u8, Release);
                if let Some(status) = child.try_wait().map_err(failure)? {
                    if !status.success() {
                        use std::io::{Read, Seek};
                        let mut log = diagnostics;
                        log.rewind().map_err(failure)?;
                        let mut message = String::new();
                        log.read_to_string(&mut message).map_err(failure)?;
                        return Err(failure(message));
                    }
                    break;
                }
                if self.pause.load(Acquire) {
                    let _ = child.kill();
                    child.wait().map_err(failure)?;
                    return Ok(false);
                }
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
        }
        self.percent.store(101, Release);
        Ok(true)
    }
}

pub fn install(location: &Path, download: &Download) -> Result<Option<PathBuf>> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Err(failure("this export package requires an Apple Silicon Mac"));
    }
    if !location.is_absolute() {
        return Err(failure("choose an absolute installation location"));
    }
    fs::create_dir_all(location).map_err(failure)?;
    let location = location.canonicalize().map_err(failure)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(location.join(".studio-export.lock"))
        .map_err(failure)?;
    lock.lock_exclusive().map_err(failure)?;
    if let Some(project) = ready(&location) {
        return Ok(Some(project));
    }
    let runtime = tempfile::Builder::new()
        .prefix("wonderduck-")
        .tempdir_in(&location)
        .map_err(failure)?;
    let root = runtime.path();
    let archive = location.join(".studio-export-20261115.1.tar.gz.part");
    if !download.fetch(&archive)? {
        return Ok(None);
    }
    if fs::metadata(&archive).map_err(failure)?.len() != SIZE
        || crate::library::sha256_file(&archive)? != SHA
    {
        fs::remove_file(&archive).map_err(failure)?;
        return Err(Error::with_code(
            ErrorCode::RuntimeChecksum,
            "export runtime package checksum mismatch",
        ));
    }
    run(Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(root))?;
    fs::remove_file(&archive).map_err(failure)?;
    let project = root.join("project");
    let mut sync = Command::new(root.join("uv"));
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name.starts_with("UV_")
            || name.starts_with("PYTHON")
            || matches!(name.as_ref(), "VIRTUAL_ENV" | "CONDA_PREFIX")
        {
            sync.env_remove(key);
        }
    }
    run(sync
        .current_dir(&project)
        .env("UV_CACHE_DIR", root.join("cache"))
        .env("UV_LINK_MODE", "clone")
        .env("UV_PROJECT_ENVIRONMENT", project.join(".venv"))
        .args([
            "sync",
            "--offline",
            "--locked",
            "--no-dev",
            "--no-editable",
            "--no-python-downloads",
            "--python",
        ])
        .arg(root.join("python/bin/python3.12")))?;
    run(Command::new(project.join(".venv/bin/python")).args([
        "-I",
        "-c",
        "import torch, onnx, mujoco",
    ]))?;
    if crate::project_tasks(&project)?.is_empty() {
        return Err(failure("installed runtime has no training tasks"));
    }
    fs::remove_dir_all(root.join("cache")).map_err(failure)?;
    let marker = tempfile::NamedTempFile::new_in(&location).map_err(failure)?;
    serde_json::to_writer(
        marker.as_file(),
        &root.file_name().unwrap_or_default().to_string_lossy(),
    )
    .map_err(failure)?;
    marker
        .persist(location.join("studio-export-runtime.json"))
        .map_err(failure)?;
    let _ = runtime.keep();
    Ok(Some(project))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_partial_or_stale_install_is_not_ready() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("studio-export-runtime.json"),
            r#""wonderduck-incomplete""#,
        )
        .unwrap();
        assert_eq!(ready(dir.path()), None);
    }

    #[test]
    #[ignore = "downloads the pinned Apple Silicon runtime and builds its offline venv"]
    fn installs_and_reuses_the_real_export_environment() {
        let dir = tempfile::tempdir().unwrap();
        let transfer = Download::default();
        let project = install(dir.path(), &transfer).unwrap().unwrap();
        assert!(!crate::project_tasks(&project).unwrap().is_empty());
        assert_eq!(ready(dir.path()), Some(project.clone()));
        assert_eq!(install(dir.path(), &transfer).unwrap(), Some(project));
    }
}
