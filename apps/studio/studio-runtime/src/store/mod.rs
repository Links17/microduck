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

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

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
    /// rollbacks. A cross-process lock is still a W4 concern.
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

    /// Take the single-writer lock for an install.
    pub fn lock(&self) -> Result<MutexGuard<'_, ()>> {
        self.lock.lock().map_err(|_| {
            Error::with_code(ErrorCode::RuntimeInstall, "component store lock poisoned")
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
    /// Dropping an unfinished upload removes the temporary file.
    pub fn upload(&self, expected_size: u64, expected_sha256: &str) -> Result<Upload> {
        let expected_sha256 = normalize_digest(expected_sha256)?;
        let destination = self.root.join(&expected_sha256);
        let (temp_path, file) = self.create_temp(&expected_sha256)?;
        Ok(Upload {
            file: Some(file),
            temp_path,
            destination,
            expected_size,
            expected_sha256,
            hasher: Some(Sha256::new()),
            written: 0,
            committed: false,
        })
    }

    fn create_temp(&self, digest: &str) -> Result<(PathBuf, File)> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..16 {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!(".tmp-{}-{sequence}-{}", std::process::id(), &digest[..8]);
            let path = self.root.join(name);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((path, file)),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(disk_error(format!(
                        "creating a temporary file in {}: {error}",
                        self.root.display()
                    )));
                }
            }
        }
        Err(disk_error(format!(
            "could not allocate a unique temporary file in {}",
            self.root.display()
        )))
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
/// The body is written to a temporary file in the store root (the same
/// filesystem as the destination, which is what makes the final rename atomic)
/// while the SHA-256 and byte count are updated. [`Upload::finish`] refuses a
/// short, long or corrupt body and leaves the destination untouched.
pub struct Upload {
    file: Option<File>,
    temp_path: PathBuf,
    destination: PathBuf,
    expected_size: u64,
    expected_sha256: String,
    hasher: Option<Sha256>,
    written: u64,
    committed: bool,
}

impl Upload {
    /// Write the next chunk of the artifact.
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let written = self.written.saturating_add(bytes.len() as u64);
        if written > self.expected_size {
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

    /// Bytes written so far.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Verify the size and digest, then atomically publish the object.
    pub fn finish(mut self) -> Result<Stored> {
        let Some(mut file) = self.file.take() else {
            return Err(disk_error("component upload already finished"));
        };
        file.flush()
            .map_err(|error| disk_error(format!("flushing the partial component: {error}")))?;
        file.sync_all()
            .map_err(|error| disk_error(format!("syncing the partial component: {error}")))?;
        drop(file);

        if self.written != self.expected_size {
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
            return Err(checksum_error(format!(
                "component sha256 mismatch: expected {}, wrote {actual}",
                self.expected_sha256
            )));
        }

        match std::fs::hard_link(&self.temp_path, &self.destination) {
            Ok(()) => {
                self.committed = true;
                if let Err(error) = std::fs::remove_file(&self.temp_path) {
                    self.committed = false;
                    tracing::warn!(
                        path = %self.temp_path.display(),
                        error = %error,
                        "could not remove a published temporary file"
                    );
                }
                debug!(digest = %self.expected_sha256, "component stored");
                Ok(Stored {
                    path: self.destination.clone(),
                    created: true,
                })
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                self.committed = true;
                if let Err(error) = std::fs::remove_file(&self.temp_path) {
                    self.committed = false;
                    tracing::warn!(
                        path = %self.temp_path.display(),
                        error = %error,
                        "could not remove a duplicate temporary file"
                    );
                }
                debug!(digest = %self.expected_sha256, "component already present in the store");
                Ok(Stored {
                    path: self.destination.clone(),
                    created: false,
                })
            }
            Err(error) => Err(disk_error(format!(
                "installing {}: {error}",
                self.destination.display()
            ))),
        }
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if let Err(error) = std::fs::remove_file(&self.temp_path)
            && error.kind() != ErrorKind::NotFound
        {
            tracing::warn!(
                path = %self.temp_path.display(),
                error = %error,
                "could not remove a partial component"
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
    fn an_unfinished_upload_removes_its_temporary_file() {
        let (_directory, store) = open_store();
        let body = b"hello runtime".as_slice();
        let mut upload = store.upload(body.len() as u64, &digest(body)).unwrap();
        upload.write(&body[..4]).unwrap();
        drop(upload);

        assert_store_is_empty(&store);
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
            let mut upload = first
                .upload(body.len() as u64, &first_digest)
                .expect("open the first upload");
            upload.write(body).expect("write the first body");
            upload.finish().expect("publish the first body").created
        });
        let second_thread = std::thread::spawn(move || {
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
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".tmp-"))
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
}
