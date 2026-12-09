//! SenseCraft pilot service client. Provider credentials never cross this boundary.
use crate::{Library, ModelOrigin, ModelRecord, library::sha256_file};
use serde::{Deserialize, de::DeserializeOwned};
use std::{io::Read, path::Path, time::Duration};
use studio_core::{
    Error, ErrorCode, Result,
    cloud::{Catalog, Job, Submission},
};

#[derive(Deserialize)]
pub struct Client {
    url: String,
    token: String,
}

fn error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::TrainingJob, message.into())
}

impl Client {
    pub fn from_file(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).map_err(|_| {
            error(format!(
                "Configure the SenseCraft GPU service in {}",
                path.display()
            ))
        })?;
        let client: Self = serde_json::from_slice(&bytes)
            .map_err(|_| error("Invalid SenseCraft service configuration"))?;
        let endpoint =
            url::Url::parse(&client.url).map_err(|_| error("Invalid SenseCraft service URL"))?;
        let local = matches!(
            endpoint.host_str(),
            Some("127.0.0.1" | "localhost" | "[::1]")
        );
        if !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || !(endpoint.scheme() == "https" || (endpoint.scheme() == "http" && local))
        {
            return Err(error("Use HTTPS for remote SenseCraft services"));
        }
        Ok(client)
    }

    fn request(&self, method: &str, path: &str) -> ureq::Request {
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(Duration::from_secs(60))
            .build();
        agent
            .request(
                method,
                &format!("{}/v1/{path}", self.url.trim_end_matches('/')),
            )
            .set("Authorization", &format!("Bearer {}", self.token))
    }

    fn decode<T: DeserializeOwned>(
        reply: std::result::Result<ureq::Response, ureq::Error>,
    ) -> Result<T> {
        let reply = reply.map_err(|e| error(e.to_string()))?;
        serde_json::from_reader(reply.into_reader()).map_err(|e| error(e.to_string()))
    }

    pub fn catalog(&self) -> Result<Catalog> {
        Self::decode(self.request("GET", "catalog").call())
    }
    pub fn jobs(&self) -> Result<Vec<Job>> {
        Self::decode(self.request("GET", "jobs").call())
    }
    pub fn submit(&self, spec: &Submission) -> Result<Job> {
        let body = serde_json::to_string(spec).map_err(|e| error(e.to_string()))?;
        Self::decode(
            self.request("POST", "jobs")
                .set("Content-Type", "application/json")
                .send_string(&body),
        )
    }
    pub fn cancel(&self, id: &str) -> Result<Job> {
        if !valid_job_id(id) {
            return Err(error("Invalid training job"));
        }
        Self::decode(self.request("POST", &format!("jobs/{id}/cancel")).call())
    }
    pub fn import(&self, id: &str, name: &str, library: &Library) -> Result<ModelRecord> {
        if !valid_job_id(id) || !matches!(name, "policy.onnx" | "checkpoint.pt") {
            return Err(error("Invalid training artifact"));
        }
        let job: Job = Self::decode(self.request("GET", &format!("jobs/{id}")).call())?;
        let artifact = job
            .artifacts
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| error("Artifact not available"))?;
        if artifact.size > 64 * 1024 * 1024 {
            return Err(error("Artifact exceeds the Studio model library limit"));
        }
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(format!("sensecraft-{}-{name}", &id[..8]));
        let reply = self
            .request("GET", &format!("jobs/{id}/{name}"))
            .call()
            .map_err(|e| error(e.to_string()))?;
        let copied = std::io::copy(
            &mut reply.into_reader().take(artifact.size + 1),
            &mut std::fs::File::create(&path)?,
        )?;
        if copied != artifact.size || sha256_file(&path)? != artifact.sha {
            return Err(error("Downloaded model failed verification"));
        }
        library.import_as(
            &path,
            ModelOrigin::Fetched,
            Some(format!("SenseCraft GPU {id}")),
            Some(job.task),
        )
    }
}

fn valid_job_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_services_may_use_http() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        for (url, allowed) in [
            ("http://127.0.0.1:7823", true),
            ("http://localhost:7823", true),
            ("https://gpu.example/api", true),
            ("http://127.0.0.1:7823@gpu.example", false),
            ("http://gpu.example", false),
        ] {
            std::fs::write(
                &path,
                serde_json::json!({"url":url,"token":"test"}).to_string(),
            )
            .unwrap();
            assert_eq!(Client::from_file(&path).is_ok(), allowed, "{url}");
        }
    }
}
