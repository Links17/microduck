//! Wire types shared by the SenseCraft training adapter and the desktop UI.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Catalog {
    pub tasks: Vec<String>,
    pub gpus: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Submission {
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
    pub resource: String,
    pub message: String,
    pub artifacts: Vec<Artifact>,
}
