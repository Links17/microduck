use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use studio_logging::LoggingConfig;
use studio_robot::RpcClient;
use studio_robot::transport::{FakeTransport, UnixTransport};
use tracing::{debug, info};

#[derive(Parser)]
#[command(name = "studio-probe", about = "Headless checks for Microduck Studio")]
struct Args {
    /// `STUDIO_LOG`/`RUST_LOG` directives, e.g. `studio_robot=debug,info`.
    #[arg(long, global = true)]
    log_level: Option<String>,
    /// Also write a daily `studio.log` under this directory.
    #[arg(long, global = true)]
    log_dir: Option<PathBuf>,
    /// Write the file layer as JSON lines.
    #[arg(long, global = true)]
    log_json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Call one method over the board's unix socket.
    Unix {
        #[arg(long)]
        socket: PathBuf,
        #[arg(long)]
        method: String,
        #[arg(long, default_value = "{}")]
        params: String,
        #[arg(long, default_value_t = 5)]
        timeout_seconds: u64,
    },
    /// Exercise the RPC client against an in-process fake transport.
    Selftest,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    run(Args::parse()).await
}

async fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let _guard = studio_logging::init(LoggingConfig {
        level: args.log_level,
        directory: args.log_dir,
        json: args.log_json,
        ..LoggingConfig::default()
    })?;

    match args.command {
        Command::Unix {
            socket,
            method,
            params,
            timeout_seconds,
        } => {
            let params: Value = serde_json::from_str(&params)?;
            let (client, session) = RpcClient::start(Box::new(UnixTransport::new(socket))).await?;
            info!(?session, "session opened");
            debug!(method, "sending rpc call");
            let result = client
                .call(&method, params, Duration::from_secs(timeout_seconds))
                .await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        Command::Selftest => selftest().await?,
    }
    Ok(())
}

async fn selftest() -> Result<(), Box<dyn std::error::Error>> {
    let (transport, handle) = FakeTransport::pair();
    let (client, _) = RpcClient::start(Box::new(transport)).await?;

    let responder = handle.clone();
    tokio::spawn(async move {
        let lines = responder.wait_sent(1).await;
        let id = serde_json::from_str::<Value>(&lines[0]).unwrap()["id"]
            .as_u64()
            .unwrap();
        responder.push(json!({"jsonrpc": "2.0", "id": id, "result": {"ok": true}}).to_string());
    });

    let result = client
        .call("robot.policies", json!({}), Duration::from_secs(1))
        .await?;
    assert_eq!(result, json!({"ok": true}));
    info!("rpc client selftest passed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    #[tokio::test]
    async fn selftest_round_trips_a_call() {
        super::selftest().await.expect("selftest");
    }

    #[tokio::test]
    async fn run_dispatches_a_unix_call() {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("robot.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut reader = BufReader::new(read);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let request: super::Value = serde_json::from_str(line.trim_end()).unwrap();
            let reply = super::json!({
                "jsonrpc": "2.0",
                "id": request["id"].clone(),
                "result": {"ok": true}
            });
            write.write_all(reply.to_string().as_bytes()).await.unwrap();
            write.write_all(b"\n").await.unwrap();
            write.shutdown().await.unwrap();
        });

        super::run(super::Args {
            log_level: Some("warn".to_owned()),
            log_dir: None,
            log_json: false,
            command: super::Command::Unix {
                socket,
                method: "robot.policies".to_owned(),
                params: "{}".to_owned(),
                timeout_seconds: 1,
            },
        })
        .await
        .expect("run unix call");
        server.await.unwrap();
    }
}
