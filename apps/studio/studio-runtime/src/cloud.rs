//! SenseCraft pilot service client. Provider credentials never cross this boundary.
use crate::{Library, ModelOrigin, ModelRecord, library::sha256_file};
use serde::{Deserialize, de::DeserializeOwned};
use std::{io::Read, path::Path, time::Duration};
use studio_core::{
    Error, ErrorCode, Result,
    cloud::{Artifact, Catalog, Job, Submission, TeachingPlan},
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
        validate_endpoint(&client.url)?;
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

    pub fn save_demonstration(
        &self,
        recording: &studio_core::cloud::Demonstration,
    ) -> Result<studio_core::cloud::DemonstrationId> {
        self.post("demonstrations", recording)
    }

    fn post<T: DeserializeOwned>(&self, path: &str, payload: &impl serde::Serialize) -> Result<T> {
        let body = serde_json::to_string(payload).map_err(|e| error(e.to_string()))?;
        Self::decode(
            self.request("POST", path)
                .set("Content-Type", "application/json")
                .send_string(&body),
        )
    }

    pub fn plans(&self) -> Result<Vec<TeachingPlan>> {
        Self::decode(self.request("GET", "plans").call())
    }
    pub fn resolve_plan(&self, goal: &str) -> Result<TeachingPlan> {
        self.plan_request("plans/resolve", goal)
    }
    pub fn save_plan(&self, goal: &str) -> Result<TeachingPlan> {
        self.plan_request("plans", goal)
    }
    fn plan_request(&self, endpoint: &str, goal: &str) -> Result<TeachingPlan> {
        self.post(endpoint, &serde_json::json!({"goal":goal}))
    }

    pub fn catalog(&self) -> Result<Catalog> {
        Self::decode(self.request("GET", "catalog").call())
    }
    pub fn jobs(&self) -> Result<Vec<Job>> {
        Self::decode(self.request("GET", "jobs").call())
    }
    pub fn submit(&self, spec: &Submission) -> Result<Job> {
        self.post("jobs", spec)
    }
    pub fn job(&self, id: &str) -> Result<Job> {
        self.job_action("GET", id, "")
    }
    pub fn cancel(&self, id: &str) -> Result<Job> {
        self.job_action("POST", id, "/cancel")
    }
    fn job_action(&self, method: &str, id: &str, suffix: &str) -> Result<Job> {
        if !valid_job_id(id) {
            return Err(error("Invalid training job"));
        }
        Self::decode(self.request(method, &format!("jobs/{id}{suffix}")).call())
    }
    pub fn import(&self, id: &str, name: &str, library: &Library) -> Result<ModelRecord> {
        if !valid_job_id(id) || !matches!(name, "policy.onnx" | "checkpoint.pt") {
            return Err(error("Invalid training artifact"));
        }
        let job = self.job(id)?;
        let artifact = job
            .artifacts
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| error("Artifact not available"))?;
        validate_download_size(name, artifact.size)?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(format!("sensecraft-{}-{name}", &id[..8]));
        self.download(id, artifact, &path)?;
        library.import_as(
            &path,
            ModelOrigin::Fetched,
            Some(match job.parent_job {
                Some(parent) => format!("SenseCraft GPU {id} · parent {parent}"),
                None => format!("SenseCraft GPU {id}"),
            }),
            Some(job.task),
        )
    }
    fn download(&self, id: &str, artifact: &Artifact, path: &Path) -> Result<()> {
        let reply = self
            .request("GET", &format!("jobs/{id}/{}", artifact.name))
            .call()
            .map_err(|e| error(e.to_string()))?;
        let copied = std::io::copy(
            &mut reply.into_reader().take(artifact.size + 1),
            &mut std::fs::File::create(path)?,
        )?;
        if copied != artifact.size || sha256_file(path)? != artifact.sha {
            return Err(error("Downloaded model failed verification"));
        }
        Ok(())
    }
}

fn validate_endpoint(raw: &str) -> Result<()> {
    let endpoint = url::Url::parse(raw).map_err(|_| error("Invalid SenseCraft service URL"))?;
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
    Ok(())
}

fn validate_download_size(name: &str, size: u64) -> Result<()> {
    let limit = if name == "policy.onnx" {
        crate::library::MAX_MODEL_BYTES
    } else {
        1 << 30 // Maximum artifact accepted by the SenseCraft service.
    };
    if size > limit {
        return Err(error(format!("Artifact exceeds the {limit}-byte limit")));
    }
    Ok(())
}

fn valid_job_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetching_a_checkpoint_verifies_the_bytes_before_library_import() {
        use std::{io::Write, net::TcpListener, thread};
        const ID: &str = "0123456789abcdef0123456789abcdef";
        let root = tempfile::tempdir().unwrap();
        let library = Library::new(root.path().join("models"));
        let file = root.path().join("source.pt");
        std::fs::write(&file, b"checkpoint").unwrap();
        let job = serde_json::json!({
            "id":ID,"task":"walk","gpu":"v-32g-p","phase":"completed","iteration":2,
            "iterations":2,"resource":"released","message":"","artifacts":[{
                "name":"checkpoint.pt","sha":sha256_file(&file).unwrap(),"size":10
            }]
        })
        .to_string();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = Client {
            url: format!("http://{}", listener.local_addr().unwrap()),
            token: "desktop".into(),
        };
        let server = thread::spawn(move || {
            for body in [
                job.as_bytes(),
                b"short",
                job.as_bytes(),
                b"checkpoint!",
                job.as_bytes(),
                b"corrupted!",
                job.as_bytes(),
                b"checkpoint",
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0u8];
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                assert!(
                    String::from_utf8(request)
                        .unwrap()
                        .contains("Authorization: Bearer desktop")
                );
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(body).unwrap();
            }
        });
        for _ in 0..3 {
            let failure = client.import(ID, "checkpoint.pt", &library).unwrap_err();
            assert!(failure.coded().contains("failed verification"));
            assert!(library.list().unwrap().is_empty());
        }
        let record = client.import(ID, "checkpoint.pt", &library).unwrap();
        assert_eq!(record.task.as_deref(), Some("walk"));
        assert_eq!(
            std::fs::read(root.path().join("models").join(&record.file)).unwrap(),
            b"checkpoint"
        );
        server.join().unwrap();
    }

    #[test]
    fn large_checkpoints_use_the_service_upload_limit() {
        assert!(validate_download_size("checkpoint.pt", 65 * 1024 * 1024).is_ok());
        assert!(validate_download_size("policy.onnx", 65 * 1024 * 1024).is_err());
        assert!(validate_download_size("checkpoint.pt", (1 << 30) + 1).is_err());
    }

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
