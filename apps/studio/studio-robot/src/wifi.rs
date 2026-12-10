//! Wi-Fi provisioning through the official laptop BLE client.
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, process::Stdio, time::Duration};
use studio_core::{Error, ErrorCode, Result};
use tokio::{io::AsyncWriteExt, process::Command};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Status,
    Scan,
    Join,
    Authorize,
}

#[derive(Default, Serialize)]
pub struct Report {
    pub networks: Vec<String>,
    pub state: Option<String>,
    pub ip4: Option<String>,
    pub ssid: Option<String>,
}
fn failure(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::TransportIo, message.into())
}
fn client() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|p| p.join(".local/bin/duckctl"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "duckctl".into())
}
pub async fn run(
    name: String,
    action: Action,
    ssid: String,
    password: String,
    pin: String,
    setup: String,
) -> Result<Report> {
    if name.trim().is_empty() {
        return Err(failure("Select a robot first"));
    }
    static RADIO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _radio = RADIO
        .try_lock()
        .map_err(|_| failure("Another Wi-Fi request is in progress"))?;
    let mut cmd = Command::new(client());
    cmd.kill_on_drop(true)
        .args(["--name", &name])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !pin.is_empty() {
        cmd.env("DUCK_PIN", pin);
    }
    match action {
        Action::Authorize => {
            cmd.args(["setup-code", "add"]).stdin(Stdio::piped());
        }
        Action::Scan => {
            cmd.args(["wifi", "scan"]);
        }
        Action::Status => {
            cmd.args(["wifi", "status"]);
        }
        Action::Join => {
            if ssid.is_empty() {
                return Err(failure("Missing network name"));
            }
            cmd.args(["wifi", "connect"]);
            if !password.is_empty() {
                cmd.arg("--psk").arg(&password);
            }
            cmd.arg("--").arg(ssid);
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| failure(format!("Cannot start duckctl: {e}")))?;
    if let Some(mut input) = child.stdin.take() {
        input
            .write_all(setup.as_bytes())
            .await
            .map_err(|_| failure("Cannot read setup code"))?;
    }
    let output = tokio::time::timeout(Duration::from_secs(100), child.wait_with_output())
        .await
        .map_err(|_| failure("Bluetooth request timed out"))?
        .map_err(|_| failure("Bluetooth client stopped"))?;
    if !output.status.success() {
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        let message = if diagnostic.contains("Peer removed pairing information") {
            "蓝牙配对记录失效，请在 Mac 蓝牙设置中忽略这台机器人后重试"
        } else if diagnostic.contains("Failed to encrypt") {
            "蓝牙加密连接超时，请断开其他客户端后重试"
        } else if diagnostic.contains("no reply") {
            "机器人响应超时，请检查配对码或设置码后重试"
        } else if diagnostic.contains("setup code") {
            "请检查机器人标签上的设置码"
        } else {
            "蓝牙请求失败，请检查机器人、配对凭据和其他客户端的连接"
        };
        return Err(failure(message));
    }
    if matches!(action, Action::Authorize) {
        return Ok(Report {
            state: Some("authorized".into()),
            ..Report::default()
        });
    }
    decode(action, &output.stdout)
}

fn decode(action: Action, stdout: &[u8]) -> Result<Report> {
    let envelope: serde_json::Value =
        serde_json::from_slice(stdout).map_err(|_| failure("Invalid duckctl response"))?;
    let result = envelope
        .get("result")
        .ok_or_else(|| failure("Robot rejected Wi-Fi request"))?;
    let mut report = Report::default();
    match action {
        Action::Scan => {
            let networks = result["networks"]
                .as_array()
                .ok_or_else(|| failure("Missing network list"))?;
            report.networks = networks
                .iter()
                .filter_map(|n| n["ssid"].as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            report.networks.sort();
            report.networks.dedup();
        }
        Action::Join if result["outcome"] != "connected" => {
            return Err(failure(format!(
                "Wi-Fi: {}",
                result["reason"].as_str().unwrap_or("unknown outcome")
            )));
        }
        _ => {
            report.state = result["state"]
                .as_str()
                .or(result["outcome"].as_str())
                .map(str::to_owned);
            report.ssid = result["ssid"].as_str().map(str::to_owned);
            report.ip4 = result["ip4"]
                .as_str()
                .filter(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok())
                .map(str::to_owned);
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_password_cannot_produce_a_connected_robot() {
        let response = br#"{"result":{"outcome":"failed","reason":"bad_key"}}"#;
        assert!(
            decode(Action::Join, response)
                .err()
                .unwrap()
                .coded()
                .contains("bad_key")
        );
    }

    #[test]
    fn connected_without_a_lease_has_no_lan_address() {
        let response = br#"{"result":{"outcome":"connected","ssid":"lab","ip4":null}}"#;
        let report = decode(Action::Join, response).unwrap();
        assert_eq!(report.state.as_deref(), Some("connected"));
        assert_eq!(report.ip4, None);
    }
}
