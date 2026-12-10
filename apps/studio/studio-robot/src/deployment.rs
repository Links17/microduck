//! WonderDuck Studio's on-device HTTP model manager.
use reqwest::{Client, Url, header::HeaderMap};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};
use studio_core::{Error, ErrorCode, Result, model};

#[derive(Clone, Deserialize, Serialize)]
pub struct DeviceModel {
    pub id: String,
    pub path: String,
    pub sha256: String,
    pub active: bool,
}

#[derive(Deserialize)]
struct Info {
    studio: bool,
    demo: bool,
    readonly: bool,
    token: String,
}

pub struct Console {
    client: Client,
    base: Url,
    headers: HeaderMap,
}

fn refused(message: impl ToString) -> Error {
    Error::with_code(ErrorCode::RpcRejected, message.to_string())
}

impl Console {
    pub async fn connect(host: &str, port: u16) -> Result<Self> {
        let host = host.trim();
        if host.is_empty() || port == 0 || host.contains(['/', '@', '?', '#']) {
            return Err(refused("请输入机器人地址和有效端口。"));
        }
        let mut base = Url::parse("http://localhost/").map_err(refused)?;
        base.set_host(Some(host)).map_err(refused)?;
        base.set_port(Some(port))
            .map_err(|_| refused("invalid port"))?;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(refused)?;
        let info: Info = client
            .get(base.join("api/info").map_err(refused)?)
            .send()
            .await
            .map_err(refused)?
            .error_for_status()
            .map_err(refused)?
            .json()
            .await
            .map_err(refused)?;
        if !info.studio || info.demo || info.readonly || info.token.is_empty() {
            return Err(refused("实机未运行支持模型管理的 Studio"));
        }
        let mut headers = HeaderMap::new();
        headers.insert("X-Console-Token", info.token.parse().map_err(refused)?);
        headers.insert(
            "X-Console-Client",
            format!("microduck-studio-{}", std::process::id())
                .parse()
                .map_err(refused)?,
        );
        headers.insert("X-Studio-Workspace", "models".parse().map_err(refused)?);
        Ok(Self {
            client,
            base,
            headers,
        })
    }

    pub async fn models(&self) -> Result<Vec<DeviceModel>> {
        #[derive(Deserialize)]
        struct Reply {
            enabled: bool,
            models: Vec<serde_json::Value>,
        }
        let reply: Reply = self
            .client
            .get(self.base.join("api/models").map_err(refused)?)
            .headers(self.headers.clone())
            .send()
            .await
            .map_err(refused)?
            .error_for_status()
            .map_err(refused)?
            .json()
            .await
            .map_err(refused)?;
        if !reply.enabled {
            return Err(refused("实机未启用策略模型"));
        }
        let mut models = Vec::<DeviceModel>::new();
        for item in reply
            .models
            .into_iter()
            .filter(|m| m["loaded"].as_bool() == Some(true))
        {
            if item["error"].as_str().is_some_and(|e| !e.is_empty()) {
                return Err(refused(item["error"].to_string()));
            }
            let model: DeviceModel = serde_json::from_value(item).map_err(refused)?;
            if !model.path.starts_with('/')
                || model.sha256.len() != 64
                || !model.sha256.bytes().all(|c| c.is_ascii_hexdigit())
                || models.iter().any(|m| m.id == model.id)
            {
                return Err(refused("实机槽位数据无效"));
            }
            models.push(model);
        }
        Ok(models)
    }

    pub async fn apply(
        &self,
        slot: &str,
        path: &Path,
        expected: Option<&str>,
    ) -> Result<DeviceModel> {
        let blob = tokio::fs::read(path).await?;
        model::check(&model::parse(&blob)?)?;
        let hash = Sha256::digest(&blob)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        if expected.is_some_and(|s| s != hash) {
            return Err(refused("模型文件与导入时的 SHA256 不一致"));
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| refused("invalid filename"))?;
        let matches = |m: &DeviceModel| {
            m.sha256 == hash && Path::new(&m.path).file_name() == path.file_name()
        };
        let current = self
            .models()
            .await?
            .into_iter()
            .find(|m| m.id == slot)
            .ok_or_else(|| refused("该槽位在实机上未加载"))?;
        if matches(&current) {
            return Ok(current);
        }
        let mut url = self.base.join("api/models/apply").map_err(refused)?;
        url.query_pairs_mut()
            .append_pair("slot", slot)
            .append_pair("name", name);
        let reply = self
            .client
            .post(url)
            .headers(self.headers.clone())
            .header("Content-Type", "application/octet-stream")
            .timeout(Duration::from_secs(180))
            .body(blob)
            .send()
            .await;
        if let Ok(r) = reply
            && r.status().is_client_error()
        {
            return Err(refused(format!("部署被拒绝：{}", r.status())));
        }
        self.models()
            .await
            .ok()
            .and_then(|list| list.into_iter().find(|m| m.id == slot && matches(m)))
            .ok_or_else(|| refused("部署结果未知，请重新连接核对槽位；未自动重试上传。"))
    }
}
