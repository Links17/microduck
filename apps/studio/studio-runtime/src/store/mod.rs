//! Content-addressed store for runtime components.
//!
//! Every object lives at `<root>/<sha256>`. A component becomes visible only
//! after the whole body has been written to a temporary file, verified against
//! the manifest's size and digest, and atomically published with a hard link.
//! A failed transfer removes its temporary file, so the store never exposes a
//! half-installed component. Two publishers of the same digest race on the
//! link: one creates the object, the other sees `AlreadyExists` and reports
//! `created = false`, so neither can claim an object it did not publish.
//!
//! The digest is also the path, so it is validated before it is joined: a
//! manifest value such as `../../etc/passwd` is rejected as a manifest error
//! instead of escaping the store root.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use fs2::FileExt;
use sha2::{Digest, Sha256};
use studio_core::{Error, ErrorCode, Result};
use tracing::debug;

const IO_CHUNK: usize = 64 * 1024;

/// A content-addressed store rooted at one directory.
#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
    /// One writer for an install that spans several components. Clones share
    /// the lock, so two installers in this process cannot interleave their
    /// rollbacks. [`Store::lock`] also takes an exclusive file lock, which is
    /// what keeps a second process out.
    lock: Arc<Mutex<()>>,
}

impl Store {
    /// Open (creating if needed) the store under `root`.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        std::fs::create_dir_all(&root)
            .map_err(|error| disk_error(format!("creating {}: {error}", root.display())))?;
        Ok(Self {
            root,
            lock: Arc::new(Mutex::new(())),
        })
    }

    /// Take the single-writer lock for an install, in this process and across
    /// processes. The file lock is released when the returned guard drops.
    pub fn lock(&self) -> Result<StoreLock<'_>> {
        let guard = self.lock.lock().map_err(|_| {
            Error::with_code(ErrorCode::RuntimeInstall, "component store lock poisoned")
        })?;
        let path = self.root.join(".lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| {
                disk_error(format!(
                    "opening the store lock {}: {error}",
                    path.display()
                ))
            })?;
        file.try_lock_exclusive().map_err(|error| {
            if error.kind() == ErrorKind::WouldBlock {
                Error::with_code(
                    ErrorCode::RuntimeInstall,
                    format!(
                        "another install is using the component store under {}",
                        self.root.display()
                    ),
                )
            } else {
                disk_error(format!("locking {}: {error}", path.display()))
            }
        })?;
        Ok(StoreLock {
            _guard: guard,
            file,
        })
    }

    /// The directory every object is stored under.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Path of a stored object. The digest is validated, so the result always
    /// stays under [`Store::root`].
    pub fn path(&self, digest: &str) -> Result<PathBuf> {
        Ok(self.root.join(normalize_digest(digest)?))
    }

    /// Whether an object with this digest is already installed.
    pub fn contains(&self, digest: &str) -> Result<bool> {
        Ok(self.path(digest)?.is_file())
    }

    /// Read a stored object into memory. Install code normally hands the path
    /// straight to the runtime; this is for verification and small assets.
    pub fn read(&self, digest: &str) -> Result<Vec<u8>> {
        let path = self.path(digest)?;
        std::fs::read(&path).map_err(|error| match error.kind() {
            ErrorKind::NotFound => Error::with_code(
                ErrorCode::RuntimeInstall,
                format!("component {} is not installed", digest.trim()),
            ),
            _ => disk_error(format!("reading {}: {error}", path.display())),
        })
    }

    /// Stream `reader` into the store, verifying `expected_size` and
    /// `expected_sha256` before the object becomes visible.
    pub fn put(
        &self,
        mut reader: impl Read,
        expected_size: u64,
        expected_sha256: &str,
    ) -> Result<PathBuf> {
        let mut upload = self.upload(expected_size, expected_sha256)?;
        let mut buffer = vec![0u8; IO_CHUNK];
        loop {
            let read = reader.read(&mut buffer).map_err(|error| {
                Error::with_code(
                    ErrorCode::RuntimeInstall,
                    format!("reading component bytes: {error}"),
                )
            })?;
            if read == 0 {
                break;
            }
            upload.write(&buffer[..read])?;
        }
        Ok(upload.finish()?.path)
    }

    /// Begin a streaming, verified write. The returned [`Upload`] hashes and
    /// counts as it writes; call [`Upload::finish`] to verify and publish it.
    ///
    /// A partial left by an earlier attempt is resumed: its bytes are hashed
    /// again and [`Upload::written`] seeds the caller's read offset. Dropping an
    /// unfinished upload keeps that partial, because the next attempt can use
    /// it; a checksum failure or an oversized body discards it.
    pub fn upload(&self, expected_size: u64, expected_sha256: &str) -> Result<Upload> {
        let expected_sha256 = normalize_digest(expected_sha256)?;
        let destination = self.root.join(&expected_sha256);
        let partial_path = self.root.join(format!(".partial-{expected_sha256}"));
        let (file, written, hasher) = self.resume_or_create(&partial_path, expected_size)?;
        Ok(Upload {
            file: Some(file),
            partial_path,
            destination,
            expected_size,
            expected_sha256,
            hasher: Some(hasher),
            written,
            committed: false,
            discard: false,
        })
    }

    fn resume_or_create(&self, path: &Path, expected_size: u64) -> Result<(File, u64, Sha256)> {
        match OpenOptions::new().read(true).write(true).open(path) {
            Ok(mut file) => {
                let length = file
                    .metadata()
                    .map_err(|error| disk_error(format!("reading {}: {error}", path.display())))?
                    .len();
                if length > expected_size {
                    drop(file);
                    std::fs::remove_file(path).map_err(|error| {
                        disk_error(format!("discarding {}: {error}", path.display()))
                    })?;
                    return self.create_partial(path);
                }
                let mut hasher = Sha256::new();
                let mut buffer = vec![0u8; IO_CHUNK];
                loop {
                    let read = file.read(&mut buffer).map_err(|error| {
                        disk_error(format!("resuming {}: {error}", path.display()))
                    })?;
                    if read == 0 {
                        break;
                    }
                    hasher.update(&buffer[..read]);
                }
                file.seek(SeekFrom::End(0))
                    .map_err(|error| disk_error(format!("resuming {}: {error}", path.display())))?;
                debug!(path = %path.display(), length, "resuming a partial component");
                Ok((file, length, hasher))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => self.create_partial(path),
            Err(error) => Err(disk_error(format!(
                "opening the partial component {}: {error}",
                path.display()
            ))),
        }
    }

    fn create_partial(&self, path: &Path) -> Result<(File, u64, Sha256)> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| {
                disk_error(format!(
                    "creating the partial component {}: {error}",
                    path.display()
                ))
            })?;
        Ok((file, 0, Sha256::new()))
    }

    /// Remove every stored object whose digest is not in `keep`.
    ///
    /// Hidden entries are left alone: `.lock` is the store's writer lock and
    /// `.partial-*` files are resumable downloads. The caller chooses the keep
    /// set (for example the current and previous manifest revisions).
    pub fn gc(&self, keep: &[&str]) -> Result<Vec<PathBuf>> {
        let _writer = self.lock()?;
        let keep: HashSet<String> = keep
            .iter()
            .map(|digest| normalize_digest(digest))
            .collect::<Result<_>>()?;
        let mut removed = Vec::new();
        for entry in std::fs::read_dir(&self.root)
            .map_err(|error| disk_error(format!("reading {}: {error}", self.root.display())))?
        {
            let entry = entry
                .map_err(|error| disk_error(format!("reading {}: {error}", self.root.display())))?;
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || keep.contains(&name) {
                continue;
            }
            let path = entry.path();
            std::fs::remove_file(&path)
                .map_err(|error| disk_error(format!("removing {}: {error}", path.display())))?;
            debug!(path = %path.display(), "removed a stale runtime component");
            removed.push(path);
        }
        Ok(removed)
    }
}

/// The store's single-writer guard: a process mutex and an exclusive file
/// lock. Both are released when this drops.
#[derive(Debug)]
pub struct StoreLock<'a> {
    _guard: MutexGuard<'a, ()>,
    file: File,
}

impl Drop for StoreLock<'_> {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

/// A completed, verified object.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Stored {
    /// The `<root>/<sha256>` path.
    pub path: PathBuf,
    /// `false` when the object was already present and this upload only
    /// re-verified it.
    pub created: bool,
}

/// A streaming write that verifies before publishing.
///
/// The body is written to a deterministic partial file in the store root (the
/// same filesystem as the destination, which is what makes the final publish
/// atomic) while SHA-256 and the byte count are updated. [`Upload::finish`]
/// refuses a short, long or corrupt body and leaves the destination untouched.
/// A partial left by a failed transfer is kept so the next attempt resumes at
/// [`Upload::written`]; only a corrupt or oversized body discards it.
pub struct Upload {
    file: Option<File>,
    partial_path: PathBuf,
    destination: PathBuf,
    expected_size: u64,
    expected_sha256: String,
    hasher: Option<Sha256>,
    written: u64,
    committed: bool,
    discard: bool,
}

impl Upload {
    /// Write the next chunk of the artifact.
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let written = self.written.saturating_add(bytes.len() as u64);
        if written > self.expected_size {
            self.discard = true;
            return Err(checksum_error(format!(
                "component is larger than the manifest allows: {written} bytes exceeds {}",
                self.expected_size
            )));
        }
        let Some(file) = self.file.as_mut() else {
            return Err(disk_error("component upload already finished"));
        };
        file.write_all(bytes)
            .map_err(|error| disk_error(format!("writing the partial component: {error}")))?;
        let Some(hasher) = self.hasher.as_mut() else {
            return Err(disk_error("component upload already finished"));
        };
        hasher.update(bytes);
        self.written = written;
        Ok(())
    }

    /// Bytes written so far, including bytes resumed from an earlier attempt.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Verify the size and digest, then atomically publish the object.
    pub fn finish(mut self) -> Result<Stored> {
        self.seal()?;
        self.publish()
    }

    fn seal(&mut self) -> Result<()> {
        let Some(mut file) = self.file.take() else {
            return Err(disk_error("component upload already finished"));
        };
        file.flush()
            .map_err(|error| disk_error(format!("flushing the partial component: {error}")))?;
        file.sync_all()
            .map_err(|error| disk_error(format!("syncing the partial component: {error}")))?;
        drop(file);

        if self.written != self.expected_size {
            self.discard = true;
            return Err(checksum_error(format!(
                "component size mismatch: expected {} bytes, wrote {}",
                self.expected_size, self.written
            )));
        }
        let Some(hasher) = self.hasher.take() else {
            return Err(disk_error("component upload already finished"));
        };
        let actual = hex_digest(&hasher.finalize());
        if !actual.eq_ignore_ascii_case(&self.expected_sha256) {
            self.discard = true;
            return Err(checksum_error(format!(
                "component sha256 mismatch: expected {}, wrote {actual}",
                self.expected_sha256
            )));
        }
        Ok(())
    }

    fn publish(mut self) -> Result<Stored> {
        match std::fs::hard_link(&self.partial_path, &self.destination) {
            Ok(()) => Ok(self.published(true, "component stored")),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                Ok(self.published(false, "component already present in the store"))
            }
            Err(error) => Err(disk_error(format!(
                "installing {}: {error}",
                self.destination.display()
            ))),
        }
    }

    fn published(&mut self, created: bool, message: &str) -> Stored {
        match std::fs::remove_file(&self.partial_path) {
            Ok(()) => self.committed = true,
            Err(error) if error.kind() == ErrorKind::NotFound => self.committed = true,
            Err(error) => {
                self.discard = true;
                tracing::warn!(
                    path = %self.partial_path.display(),
                    error = %error,
                    "could not remove a published partial file"
                );
            }
        }
        debug!(digest = %self.expected_sha256, "{}", message);
        Stored {
            path: self.destination.clone(),
            created,
        }
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if self.committed || !self.discard {
            return;
        }
        if let Err(error) = std::fs::remove_file(&self.partial_path)
            && error.kind() != ErrorKind::NotFound
        {
            tracing::warn!(
                path = %self.partial_path.display(),
                error = %error,
                "could not discard a partial component"
            );
        }
    }
}

fn normalize_digest(digest: &str) -> Result<String> {
    let digest = digest.trim();
    if digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(digest.to_ascii_lowercase())
    } else {
        Err(Error::with_code(
            ErrorCode::RuntimeManifest,
            format!("invalid sha256 digest: {digest}"),
        ))
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn checksum_error(message: impl std::fmt::Display) -> Error {
    Error::with_code(ErrorCode::RuntimeChecksum, message.to_string())
}

fn disk_error(message: impl std::fmt::Display) -> Error {
    Error::with_code(ErrorCode::RuntimeDisk, message.to_string())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn digest(body: &[u8]) -> String {
        hex_digest(&Sha256::digest(body))
    }

    fn open_store() -> (tempfile::TempDir, Store) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("cas")).unwrap();
        (directory, store)
    }

    fn assert_store_is_empty(store: &Store) {
        let entries: Vec<_> = std::fs::read_dir(store.root()).unwrap().collect();
        assert!(entries.is_empty(), "store root is not empty: {entries:?}");
    }

    #[test]
    fn put_read_contains_and_path_round_trip() {
        let (_directory, store) = open_store();
        let body = b"hello runtime".as_slice();
        let digest = digest(body);

        assert!(!store.contains(&digest).unwrap());
        let path = store
            .put(Cursor::new(body), body.len() as u64, &digest)
            .unwrap();

        assert_eq!(path, store.path(&digest).unwrap());
        assert!(store.contains(&digest).unwrap());
        assert_eq!(store.read(&digest).unwrap(), body);
    }

    #[test]
    fn a_wrong_hash_is_rejected_and_leaves_nothing_behind() {
        let (_directory, store) = open_store();
        let body = b"hello runtime".as_slice();
        let wrong = digest(b"a different body");

        let error = store
            .put(Cursor::new(body), body.len() as u64, &wrong)
            .unwrap_err();

        assert_eq!(error.code(), ErrorCode::RuntimeChecksum);
        assert_store_is_empty(&store);
    }

    #[test]
    fn a_wrong_size_is_rejected_and_leaves_nothing_behind() {
        let (_directory, store) = open_store();
        let body = b"hello runtime".as_slice();
        let digest = digest(body);

        let error = store
            .put(Cursor::new(body), body.len() as u64 + 3, &digest)
            .unwrap_err();

        assert_eq!(error.code(), ErrorCode::RuntimeChecksum);
        assert_store_is_empty(&store);
    }

    #[test]
    fn an_oversized_body_is_rejected_while_streaming() {
        let (_directory, store) = open_store();
        let body = b"hello runtime".as_slice();
        let digest = digest(body);

        let error = store
            .put(Cursor::new(body), body.len() as u64 - 1, &digest)
            .unwrap_err();

        assert_eq!(error.code(), ErrorCode::RuntimeChecksum);
        assert_store_is_empty(&store);
    }

    #[test]
    fn an_unfinished_upload_keeps_a_partial_that_the_next_attempt_resumes() {
        let (_directory, store) = open_store();
        let body = b"hello runtime".as_slice();
        let digest = digest(body);
        let mut upload = store.upload(body.len() as u64, &digest).unwrap();
        upload.write(&body[..4]).unwrap();
        drop(upload);

        let partial = store.root().join(format!(".partial-{digest}"));
        assert_eq!(std::fs::read(&partial).unwrap(), &body[..4]);

        let mut resumed = store.upload(body.len() as u64, &digest).unwrap();
        assert_eq!(resumed.written(), 4);
        resumed.write(&body[4..]).unwrap();
        resumed.finish().unwrap();

        assert_eq!(store.read(&digest).unwrap(), body);
        assert!(
            !partial.exists(),
            "the partial should be gone after publish"
        );
    }

    #[test]
    fn an_oversized_partial_is_discarded_before_resuming() {
        let (_directory, store) = open_store();
        let body = b"artifact".as_slice();
        let digest = digest(body);
        let partial = store.root().join(format!(".partial-{digest}"));
        std::fs::write(&partial, b"much more than the manifest allows").unwrap();

        let upload = store.upload(body.len() as u64, &digest).unwrap();
        assert_eq!(upload.written(), 0);
        assert_eq!(std::fs::read(&partial).unwrap().len(), 0);
    }

    #[test]
    fn concurrent_publishers_create_one_object() {
        let (_directory, store) = open_store();
        let body = b"same artifact".as_slice();
        let digest = digest(body);

        let first = store.clone();
        let second = store.clone();
        let first_digest = digest.clone();
        let second_digest = digest.clone();
        let first_thread = std::thread::spawn(move || {
            let _writer = first.lock().expect("first writer lock");
            let mut upload = first
                .upload(body.len() as u64, &first_digest)
                .expect("open the first upload");
            upload.write(body).expect("write the first body");
            upload.finish().expect("publish the first body").created
        });
        let second_thread = std::thread::spawn(move || {
            let _writer = second.lock().expect("second writer lock");
            let mut upload = second
                .upload(body.len() as u64, &second_digest)
                .expect("open the second upload");
            upload.write(body).expect("write the second body");
            upload.finish().expect("publish the second body").created
        });

        let created = [
            first_thread.join().expect("first publisher"),
            second_thread.join().expect("second publisher"),
        ];
        assert_eq!(created.into_iter().filter(|created| *created).count(), 1);
        assert!(store.contains(&digest).unwrap());
        assert_eq!(store.read(&digest).unwrap(), body);

        let leftovers: Vec<_> = std::fs::read_dir(store.root())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".partial-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files leaked: {leftovers:?}"
        );
    }

    #[test]
    fn a_digest_that_is_not_hex_is_a_manifest_error() {
        let (_directory, store) = open_store();
        let error = store.path("../../etc/passwd").unwrap_err();
        assert_eq!(error.code(), ErrorCode::RuntimeManifest);
        assert_eq!(
            store.contains("not-a-digest").unwrap_err().code(),
            ErrorCode::RuntimeManifest
        );
    }

    #[test]
    fn a_second_store_cannot_take_the_writer_lock() {
        let (_directory, store) = open_store();
        let first = store.lock().unwrap();
        let other = Store::open(store.root()).unwrap();
        let error = other.lock().unwrap_err();
        assert_eq!(error.code(), ErrorCode::RuntimeInstall);
        assert!(error.to_string().contains("another install"));

        drop(first);
        let _second = other.lock().unwrap();
    }

    #[test]
    fn gc_removes_objects_outside_the_keep_set_and_leaves_hidden_files_alone() {
        let (_directory, store) = open_store();
        let kept = b"kept".as_slice();
        let stale = b"stale".as_slice();
        let kept_digest = digest(kept);
        let stale_digest = digest(stale);
        store
            .put(Cursor::new(kept), kept.len() as u64, &kept_digest)
            .unwrap();
        store
            .put(Cursor::new(stale), stale.len() as u64, &stale_digest)
            .unwrap();
        let partial = store.root().join(".partial-abcdef");
        std::fs::write(&partial, b"unfinished").unwrap();

        let removed = store.gc(&[&kept_digest]).unwrap();

        assert_eq!(removed, [store.path(&stale_digest).unwrap()]);
        assert!(store.contains(&kept_digest).unwrap());
        assert!(!store.contains(&stale_digest).unwrap());
        assert!(partial.exists());
        assert!(store.root().join(".lock").exists());
    }

    #[test]
    fn gc_rejects_a_keep_set_that_is_not_a_digest() {
        let (_directory, store) = open_store();
        let error = store.gc(&["../../etc/passwd"]).unwrap_err();
        assert_eq!(error.code(), ErrorCode::RuntimeManifest);
    }
}
