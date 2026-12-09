//! Wire types shared by the SenseCraft training adapter and the desktop UI.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Catalog {
    pub tasks: Vec<String>,
    pub gpus: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Submission {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_job: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demonstration: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    pub key: String,
    pub task: String,
    pub gpu: String,
    pub iterations: u32,
    pub environments: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Artifact {
    pub name: String,
    pub sha: String,
    pub size: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Job {
    #[serde(default)]
    pub parent_job: Option<String>,
    #[serde(default)]
    pub demonstration: Option<String>,
    pub id: String,
    pub task: String,
    pub gpu: String,
    pub phase: String,
    pub iteration: u32,
    pub iterations: u32,
    #[serde(default)]
    pub created_ms: u64,
    #[serde(default)]
    pub environments: u32,
    #[serde(default)]
    pub samples: Vec<Sample>,
    pub resource: String,
    pub message: String,
    pub artifacts: Vec<Artifact>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Sample {
    pub iteration: u32,
    pub reward: f64,
    pub episode_length: Option<f64>,
    pub eta: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct TeachingPlan {
    pub id: String,
    pub goal: String,
    pub task: Option<String>,
    pub bundle: String,
}

#[derive(Deserialize, Serialize)]
pub struct Demonstration {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<std::collections::BTreeMap<String, String>>,
    pub version: String,
    pub task: String,
    pub episodes: Vec<Episode>,
}

#[derive(Deserialize, Serialize)]
pub struct Episode {
    pub seed: u32,
    pub initial: Vec<f64>,
    pub frames: Vec<ControlFrame>,
}

#[derive(Deserialize, Serialize)]
pub struct ControlFrame {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expert: Option<Vec<f64>>,
    pub tick: u32,
    pub phase: String,
    pub obs: Vec<f64>,
    pub action: Vec<f64>,
}

#[derive(Deserialize, Serialize)]
pub struct DemonstrationId {
    pub id: String,
}

/// Resolve the training job that supplied a library artifact, including older imports.
pub fn origin_job(source: Option<&str>) -> Option<&str> {
    let id = source?
        .strip_prefix("SenseCraft GPU ")?
        .split_whitespace()
        .next()?;
    (id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())).then_some(id)
}
#[cfg(test)]
mod tests {
    use super::origin_job;
    #[test]
    fn origin_uses_the_child_job_in_a_checkpoint_lineage() {
        assert_eq!(
            origin_job(Some(
                "SenseCraft GPU 0123456789abcdef0123456789abcdef · parent fedcba9876543210fedcba9876543210"
            )),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert_eq!(origin_job(Some("local import")), None);
        for input in [
            None,
            Some("SenseCraft GPU "),
            Some("SenseCraft GPU bad"),
            Some("SenseCraft GPU 0123456789abcdef0123456789abcdeg"),
        ] {
            assert_eq!(origin_job(input), None);
        }
    }
}
