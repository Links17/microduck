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
    let args = Args::parse();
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
