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
