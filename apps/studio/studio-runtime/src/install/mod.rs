//! Plan, fetch and store the runtime components a request needs.
//!
//! [`Manifest::resolve`] owns dependency order; this module walks that order,
//! asks the [`Source`] only for components the [`Store`] does not already
//! hold, and lets the store verify and atomically publish each object.
//!
//! A failure anywhere rolls back exactly the objects this run created, so an
//! interrupted install leaves neither a visible component nor a temporary
//! file behind. Components that were already in the content-addressed store
//! are left alone: they are not this run's artifacts to remove.
//!
//! The install takes the store's single-writer lock. Two installs in the same
//! process therefore cannot interleave a rollback with the other's publish;
//! cross-process locking remains a W4 concern.

use std::path::PathBuf;

use studio_core::{Error, ErrorCode, Result};
use tracing::{debug, error, info, warn};

use crate::disk::{DiskSpace, SystemDisk};
use crate::manifest::{Component, Manifest};
use crate::source::Source;
use crate::store::{Store, Stored};

const CHUNK: usize = 64 * 1024;

/// One component the install published.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstalledComponent {
    pub id: String,
    pub sha256: String,
    pub path: PathBuf,
}

/// Everything a successful install published, in dependency order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct InstallReport {
    pub components: Vec<InstalledComponent>,
}

impl InstallReport {
    pub fn len(&self) -> usize {
        self.components.len()
    }

    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }
}

/// Drives one install against a store and a source.
pub struct Installer<'a, S: Source, D: DiskSpace = SystemDisk> {
    store: &'a Store,
    source: &'a mut S,
    disk: D,
}

impl<'a, S: Source> Installer<'a, S, SystemDisk> {
    pub fn new(store: &'a Store, source: &'a mut S) -> Self {
        Self {
            store,
            source,
            disk: SystemDisk,
        }
    }
}

impl<'a, S: Source, D: DiskSpace> Installer<'a, S, D> {
    pub fn with_disk(store: &'a Store, source: &'a mut S, disk: D) -> Self {
        Self {
            store,
            source,
            disk,
        }
    }

    /// Resolve `wanted` through the manifest, then fetch and store every
    /// component it needs. Returns the published paths in dependency order;
    /// on failure nothing from this run remains installed.
    pub fn install(&mut self, manifest: &Manifest, wanted: &[&str]) -> Result<InstallReport> {
        let _single_writer = self.store.lock()?;
        let resolved = manifest.resolve(wanted)?;
        self.check_disk(&resolved)?;
        info!(components = resolved.len(), "installing runtime components");

        let mut created = Vec::new();
        match self.install_resolved(&resolved, &mut created) {
            Ok(report) => {
                info!(
                    components = report.components.len(),
                    "runtime components installed"
                );
                Ok(report)
            }
            Err(error) => {
                rollback(&created);
                error!(error = %error.coded(), "runtime install failed");
                Err(error)
            }
        }
    }

    /// Refuse a download that cannot fit, before the first byte is written.
    /// Components already in the store are excluded: they need no room.
    fn check_disk(&self, resolved: &[&Component]) -> Result<()> {
        let mut needed = 0u64;
        for component in resolved {
            if !self.store.contains(&component.sha256)? {
                needed = needed.saturating_add(component.size);
            }
        }
        if needed == 0 {
            return Ok(());
        }
        let available = self.disk.available(self.store.root())?;
        if available < needed {
            return Err(Error::with_code(
                ErrorCode::RuntimeDisk,
                format!(
                    "runtime needs {needed} bytes but {} has {available} available",
                    self.store.root().display()
                ),
            ));
        }
        debug!(needed, available, "runtime disk check passed");
        Ok(())
    }

    fn install_resolved(
        &mut self,
        resolved: &[&Component],
        created: &mut Vec<PathBuf>,
    ) -> Result<InstallReport> {
        let mut report = InstallReport::default();
        let mut buffer = vec![0u8; CHUNK];
        for component in resolved {
            let path = self.install_one(component, &mut buffer, created)?;
            report.components.push(InstalledComponent {
                id: component.id.clone(),
                sha256: component.sha256.trim().to_ascii_lowercase(),
                path,
            });
        }
        Ok(report)
    }

    fn install_one(
        &mut self,
        component: &Component,
        buffer: &mut [u8],
        created: &mut Vec<PathBuf>,
    ) -> Result<PathBuf> {
        if self.store.contains(&component.sha256)? {
            debug!(component = %component.id, "runtime component already stored");
            return self.store.path(&component.sha256);
        }

        self.check_advertised_size(component)?;
        let stored = self.fetch(component, buffer)?;
        if stored.created {
            created.push(stored.path.clone());
        }
        Ok(stored.path)
    }

    fn check_advertised_size(&mut self, component: &Component) -> Result<()> {
        if let Some(advertised) = self.source.content_length(&component.url)?
            && advertised != component.size
        {
            return Err(Error::with_code(
                ErrorCode::RuntimeChecksum,
                format!(
                    "component {} size mismatch: manifest says {} bytes, source reports {advertised}",
                    component.id, component.size
                ),
            ));
        }
        Ok(())
    }

    fn fetch(&mut self, component: &Component, buffer: &mut [u8]) -> Result<Stored> {
        debug!(
            component = %component.id,
            bytes = component.size,
            "fetching runtime component"
        );
        let mut upload = self.store.upload(component.size, &component.sha256)?;
        let mut offset = upload.written();
        if offset > 0 {
            debug!(component = %component.id, offset, "resuming a partial component");
        }
        while offset < component.size {
            let want = (component.size - offset).min(buffer.len() as u64) as usize;
            let read = self
                .source
                .read_at(&component.url, offset, &mut buffer[..want])?;
            if read == 0 {
                return Err(Error::with_code(
                    ErrorCode::RuntimeInstall,
                    format!(
                        "component {} truncated at {offset} of {} bytes",
                        component.id, component.size
                    ),
                ));
            }
            if read > want {
                return Err(Error::with_code(
                    ErrorCode::RuntimeInstall,
                    format!("source returned {read} bytes for a {want}-byte request"),
                ));
            }
            upload.write(&buffer[..read])?;
            offset += read as u64;
        }
        upload.finish()
    }
}

fn rollback(created: &[PathBuf]) {
    for path in created {
        match std::fs::remove_file(path) {
            Ok(()) => debug!(path = %path.display(), "rolled back a stored component"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                warn!(path = %path.display(), error = %error, "could not roll back a stored component");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use sha2::{Digest, Sha256};

    use super::*;

    fn digest(body: &[u8]) -> String {
        let sum = Sha256::digest(body);
        let mut text = String::with_capacity(64);
        use std::fmt::Write as _;
        for byte in sum {
            let _ = write!(text, "{byte:02x}");
        }
        text
    }

    fn component(id: &str, body: &[u8]) -> Component {
        Component {
            id: id.to_owned(),
            url: format!("fake://{id}"),
            size: body.len() as u64,
            sha256: digest(body),
            deps: Vec::new(),
        }
    }

    fn manifest(components: Vec<Component>) -> Manifest {
        Manifest {
            schema: 1,
            revision: "test-1".to_owned(),
            platform: "macos-arm64".to_owned(),
            accelerator: crate::manifest::Accelerator::Cpu,
            components,
        }
    }

    fn open_store() -> (tempfile::TempDir, Store) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("cas")).unwrap();
        (directory, store)
    }

    fn assert_store_is_empty(store: &Store) {
        let entries: Vec<_> = std::fs::read_dir(store.root())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
            .collect();
        assert!(entries.is_empty(), "store has visible entries: {entries:?}");
    }

    #[test]
    fn installs_dependencies_before_dependents() {
        let base = b"python-base".as_slice();
        let sim = b"sim-cpu".as_slice();
        let (_directory, store) = open_store();
        let mut source = crate::source::FakeSource::new();
        source.serve("fake://python-base", base);
        source.serve("fake://sim-cpu", sim);

        let mut sim_component = component("sim-cpu", sim);
        sim_component.deps = vec!["python-base".to_owned()];
        let manifest = manifest(vec![component("python-base", base), sim_component]);

        let report = Installer::new(&store, &mut source)
            .install(&manifest, &["sim-cpu"])
            .unwrap();

        let ids: Vec<&str> = report
            .components
            .iter()
            .map(|installed| installed.id.as_str())
            .collect();
        assert_eq!(ids, ["python-base", "sim-cpu"]);
        assert_eq!(store.read(&digest(base)).unwrap(), base);
        assert_eq!(store.read(&digest(sim)).unwrap(), sim);
        for installed in &report.components {
            assert_eq!(installed.path, store.path(&installed.sha256).unwrap());
        }
    }

    #[test]
    fn a_truncated_source_rolls_back_the_components_already_stored() {
        let base = b"python-base".as_slice();
        let sim = b"0123456789".as_slice();
        let (_directory, store) = open_store();
        let mut source = crate::source::FakeSource::new();
        source.serve("fake://python-base", base);
        source.truncated("fake://sim-cpu", sim, 4);

        let mut sim_component = component("sim-cpu", sim);
        sim_component.deps = vec!["python-base".to_owned()];
        let manifest = manifest(vec![component("python-base", base), sim_component]);

        let error = Installer::new(&store, &mut source)
            .install(&manifest, &["sim-cpu"])
            .unwrap_err();

        assert_eq!(error.code(), ErrorCode::RuntimeInstall);
        assert!(error.to_string().contains("truncated"));
        assert_store_is_empty(&store);
    }

    #[test]
    fn a_wrong_hash_fails_the_install_and_leaves_nothing_behind() {
        let good = b"good bytes".as_slice();
        let corrupt = b"bad! bytes".as_slice();
        assert_eq!(good.len(), corrupt.len());
        let (_directory, store) = open_store();
        let mut source = crate::source::FakeSource::new();
        source.wrong_hash("fake://sim-cpu", corrupt);
        let manifest = manifest(vec![component("sim-cpu", good)]);

        let error = Installer::new(&store, &mut source)
            .install(&manifest, &["sim-cpu"])
            .unwrap_err();

        assert_eq!(error.code(), ErrorCode::RuntimeChecksum);
        assert!(error.to_string().contains("sha256 mismatch"));
        assert_store_is_empty(&store);
    }

    #[test]
    fn a_wrong_size_fails_the_install_and_leaves_nothing_behind() {
        let body = b"artifact".as_slice();
        let (_directory, store) = open_store();
        let mut source = crate::source::FakeSource::new();
        source.wrong_size("fake://sim-cpu", body);

        let mut component = component("sim-cpu", body);
        component.size += 7; // the manifest is wrong about the object
        let manifest = manifest(vec![component]);

        let error = Installer::new(&store, &mut source)
            .install(&manifest, &["sim-cpu"])
            .unwrap_err();

        assert_eq!(error.code(), ErrorCode::RuntimeChecksum);
        assert!(error.to_string().contains("size mismatch"));
        assert_store_is_empty(&store);
    }

    #[test]
    fn http_status_errors_fail_the_install() {
        for status in [429u16, 500] {
            let (_directory, store) = open_store();
            let mut source = crate::source::FakeSource::new();
            source.status("fake://sim-cpu", status);
            let manifest = manifest(vec![component("sim-cpu", b"artifact")]);

            let error = Installer::new(&store, &mut source)
                .install(&manifest, &["sim-cpu"])
                .unwrap_err();

            assert_eq!(error.code(), ErrorCode::RuntimeInstall);
            assert!(error.to_string().contains(&status.to_string()));
            assert_store_is_empty(&store);
        }
    }

    #[test]
    fn a_short_disk_refuses_before_fetching() {
        let body = b"0123456789".as_slice();
        let (_directory, store) = open_store();
        // No routes: a fetch would fail differently, so this pins the order.
        let mut source = crate::source::FakeSource::new();
        let manifest = manifest(vec![component("sim-cpu", body)]);

        let error =
            Installer::with_disk(&store, &mut source, crate::disk::FixedDisk { available: 3 })
                .install(&manifest, &["sim-cpu"])
                .unwrap_err();

        assert_eq!(error.code(), ErrorCode::RuntimeDisk);
        assert!(error.to_string().contains("needs 10 bytes"));
        assert_store_is_empty(&store);
    }

    #[test]
    fn a_store_hit_is_not_counted_against_free_space() {
        let body = b"artifact".as_slice();
        let (_directory, store) = open_store();
        store
            .put(Cursor::new(body), body.len() as u64, &digest(body))
            .unwrap();
        let mut source = crate::source::FakeSource::new();
        let manifest = manifest(vec![component("sim-cpu", body)]);

        let report =
            Installer::with_disk(&store, &mut source, crate::disk::FixedDisk { available: 0 })
                .install(&manifest, &["sim-cpu"])
                .unwrap();

        assert_eq!(report.components.len(), 1);
    }
}
