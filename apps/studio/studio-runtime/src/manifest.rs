use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use studio_core::{Error, ErrorCode, Result};
use tracing::debug;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Accelerator {
    Cpu,
    Cuda,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Component {
    pub id: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub deps: Vec<String>,
}

/// A runtime is a set of independently downloadable components, not one
/// archive. The studio can then fetch the simulation body without pulling a
/// multi-gigabyte CUDA training stack.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Manifest {
    pub schema: u32,
    pub revision: String,
    pub platform: String,
    pub accelerator: Accelerator,
    pub components: Vec<Component>,
}

impl Manifest {
    /// Resolve `wanted` and its dependencies into install order.
    pub fn resolve(&self, wanted: &[&str]) -> Result<Vec<&Component>> {
        debug!(wanted = ?wanted, "resolving runtime components");
        let by_id: HashMap<&str, &Component> = self
            .components
            .iter()
            .map(|component| (component.id.as_str(), component))
            .collect();
        let mut ordered = Vec::new();
        let mut visiting = HashSet::new();
        let mut done = HashSet::new();
        for id in wanted {
            visit(id, &by_id, &mut visiting, &mut done, &mut ordered)?;
        }
        debug!(count = ordered.len(), "runtime components resolved");
        Ok(ordered)
    }
}

fn visit<'a>(
    id: &str,
    by_id: &HashMap<&'a str, &'a Component>,
    visiting: &mut HashSet<String>,
    done: &mut HashSet<String>,
    ordered: &mut Vec<&'a Component>,
) -> Result<()> {
    if done.contains(id) {
        return Ok(());
    }
    if !visiting.insert(id.to_owned()) {
        return Err(Error::with_code(
            ErrorCode::RuntimeManifest,
            format!("runtime component cycle at {id}"),
        ));
    }
    let component = by_id.get(id).ok_or_else(|| {
        Error::with_code(
            ErrorCode::RuntimeManifest,
            format!("runtime component missing: {id}"),
        )
    })?;
    for dep in &component.deps {
        visit(dep, by_id, visiting, done, ordered)?;
    }
    visiting.remove(id);
    done.insert(id.to_owned());
    ordered.push(component);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Manifest {
        serde_json::from_value(serde_json::json!({
            "schema": 1,
            "revision": "test-1",
            "platform": "macos-arm64",
            "accelerator": "cpu",
            "components": [
                {"id": "python-base", "url": "https://example/base", "size": 1, "sha256": "00"},
                {"id": "sim-cpu", "url": "https://example/sim", "size": 2, "sha256": "01", "deps": ["python-base"]},
                {"id": "train-cuda", "url": "https://example/train", "size": 3, "sha256": "02", "deps": ["python-base"]}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn resolves_dependencies_before_dependents() {
        let manifest = manifest();
        let order: Vec<&str> = manifest
            .resolve(&["sim-cpu"])
            .unwrap()
            .into_iter()
            .map(|component| component.id.as_str())
            .collect();
        assert_eq!(order, ["python-base", "sim-cpu"]);
    }

    #[test]
    fn rejects_a_missing_component() {
        let error = manifest().resolve(&["missing"]).unwrap_err();
        assert!(error.to_string().contains("runtime component missing"));
    }

    #[test]
    fn rejects_a_cycle() {
        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "schema": 1,
            "revision": "test-1",
            "platform": "linux-x64",
            "accelerator": "cuda",
            "components": [
                {"id": "a", "url": "https://example/a", "size": 1, "sha256": "00", "deps": ["b"]},
                {"id": "b", "url": "https://example/b", "size": 1, "sha256": "01", "deps": ["a"]}
            ]
        }))
        .unwrap();
        let error = manifest.resolve(&["a"]).unwrap_err();
        assert!(error.to_string().contains("cycle"));
    }
}
