//! Free-space checking before a component download.
//!
//! The check is a guard rail, not a reservation: the download can still fail
//! on disk full, and that path is handled by the store. It exists because the
//! common failure — a runtime install that fills the user's disk halfway
//! through — is worth refusing before the first byte.

use std::path::Path;

use studio_core::{Error, ErrorCode, Result};

/// Where the installer asks how much room it has.
pub trait DiskSpace {
    /// Bytes available at `path`.
    fn available(&self, path: &Path) -> Result<u64>;
}

/// The real filesystem answer.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemDisk;

impl DiskSpace for SystemDisk {
    fn available(&self, path: &Path) -> Result<u64> {
        fs2::available_space(path).map_err(|error| {
            Error::with_code(
                ErrorCode::RuntimeDisk,
                format!("checking free space at {}: {error}", path.display()),
            )
        })
    }
}

/// A fixed answer, for tests and for a caller that already measured.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FixedDisk {
    pub available: u64,
}

impl DiskSpace for FixedDisk {
    fn available(&self, _path: &Path) -> Result<u64> {
        Ok(self.available)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_disk_answers_for_an_existing_directory() {
        let directory = tempfile::tempdir().unwrap();
        assert!(SystemDisk.available(directory.path()).unwrap() > 0);
    }

    #[test]
    fn a_fixed_disk_answers_without_touching_the_filesystem() {
        assert_eq!(
            FixedDisk { available: 42 }
                .available(Path::new("/nope"))
                .unwrap(),
            42
        );
    }
}
