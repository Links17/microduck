//! Supervise one runtime sidecar process.
//!
//! The studio starts a `duck-body`/training sidecar and needs four things from
//! it: a port nobody else is using, a health signal, bounded logs, and a
//! guarantee that stopping the panel stops the whole process tree. The child is
//! put in its own process group so a helper it spawns cannot outlive it, and a
//! crash loops only within a restart budget.
//!
//! The supervisor is synchronous. The Tauri shell already owns an async
//! runtime; a process that is polled and slept on is simpler to test and does
//! not tie the adapter to tokio.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use studio_core::{Error, ErrorCode, Result};
use tracing::{info, warn};

/// What to launch. `{port}` in any argument is replaced with the reserved port.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub port: Option<u16>,
    /// The working directory the process starts in. A training run writes its
    /// `logs/` tree under the repository root, so it must not inherit the app's.
    pub cwd: Option<PathBuf>,
}

impl LaunchSpec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
            port: None,
            cwd: None,
        }
    }

    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args(mut self, args: impl IntoIterator<Item = String>) -> Self {
        self.args.extend(args);
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    pub fn port(mut self, port: u16) -> Self {
        self.port = Some(port);
        self
    }

    pub fn cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SupervisorConfig {
    pub log_lines: usize,
    pub max_restarts: u32,
    pub restart_window: Duration,
    pub health_timeout: Duration,
    pub stop_grace: Duration,
    pub ready_timeout: Duration,
    /// Append every captured line to this file as well as the in-memory ring.
    pub log_file: Option<PathBuf>,
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        Self {
            log_lines: 2_000,
            max_restarts: 3,
            restart_window: Duration::from_secs(60),
            health_timeout: Duration::from_millis(500),
            stop_grace: Duration::from_secs(2),
            ready_timeout: Duration::from_secs(10),
            log_file: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Stopped,
    Running,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum HealthCheck {
    Tcp(u16),
    Unix(PathBuf),
    /// No endpoint: the process is ready as soon as it is spawned. A training
    /// run has no health port, and waiting for one would never finish.
    Process,
}

pub struct Supervisor {
    spec: LaunchSpec,
    config: SupervisorConfig,
    health_check: HealthCheck,
    child: Option<Child>,
    status: Status,
    last_exit: Option<ExitStatus>,
    started_at: Option<Instant>,
    restarts: VecDeque<Instant>,
    logs: Arc<Mutex<VecDeque<String>>>,
}

impl Supervisor {
    /// Reserve a port (unless the spec names one) and prepare to launch. Readiness
    /// is a TCP connect to that port.
    pub fn new(spec: LaunchSpec, config: SupervisorConfig) -> Result<Self> {
        let port = match spec.port {
            Some(port) => port,
            None => reserve_port()?,
        };
        Ok(Self::build(
            spec,
            HealthCheck::Tcp(port),
            SupervisorConfig {
                log_lines: config.log_lines.max(1),
                ..config
            },
        ))
    }

    /// A child whose readiness is a Unix socket, such as `robotd --sim`. No port is
    /// reserved and `{port}` is not meaningful in the arguments.
    pub fn unix(spec: LaunchSpec, socket: PathBuf, config: SupervisorConfig) -> Result<Self> {
        Ok(Self::build(
            spec,
            HealthCheck::Unix(socket),
            SupervisorConfig {
                log_lines: config.log_lines.max(1),
                ..config
            },
        ))
    }

    /// A long-running command with no readiness endpoint, such as a training
    /// run. `{port}` is not meaningful in the arguments.
    pub fn process(spec: LaunchSpec, config: SupervisorConfig) -> Result<Self> {
        Ok(Self::build(
            spec,
            HealthCheck::Process,
            SupervisorConfig {
                log_lines: config.log_lines.max(1),
                ..config
            },
        ))
    }

    fn build(spec: LaunchSpec, health_check: HealthCheck, config: SupervisorConfig) -> Self {
        Self {
            spec,
            config,
            health_check,
            child: None,
            status: Status::Stopped,
            last_exit: None,
            started_at: None,
            restarts: VecDeque::new(),
            logs: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    /// The reserved TCP port, when readiness is a TCP connect.
    pub fn port(&self) -> Option<u16> {
        match self.health_check {
            HealthCheck::Tcp(port) => Some(port),
            HealthCheck::Unix(_) | HealthCheck::Process => None,
        }
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn last_exit(&self) -> Option<ExitStatus> {
        self.last_exit
    }

    pub fn started_at(&self) -> Option<Instant> {
        self.started_at
    }

    /// Start the sidecar. Idempotent while it is running.
    pub fn start(&mut self) -> Result<()> {
        if self.child.is_some() {
            return Ok(());
        }
        self.restarts.clear();
        self.spawn()
    }

    /// Wait until the sidecar is reachable.
    pub fn wait_ready(&mut self) -> Result<()> {
        let deadline = Instant::now() + self.config.ready_timeout;
        loop {
            if self.health() {
                self.status = Status::Running;
                return Ok(());
            }
            self.poll()?;
            if matches!(self.status, Status::Failed | Status::Stopped) {
                return Err(launch_error(format!(
                    "sidecar did not become ready: {:?}",
                    self.last_exit
                )));
            }
            if Instant::now() >= deadline {
                return Err(launch_error("sidecar readiness timed out"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// One connect to the readiness endpoint.
    pub fn health(&self) -> bool {
        match &self.health_check {
            HealthCheck::Tcp(port) => {
                let address = std::net::SocketAddr::from(([127, 0, 0, 1], *port));
                TcpStream::connect_timeout(&address, self.config.health_timeout).is_ok()
            }
            HealthCheck::Unix(socket) => unix_connect(socket, self.config.health_timeout),
            HealthCheck::Process => self.child.is_some() && self.status == Status::Running,
        }
    }

    /// Reap a finished child and restart it while the budget allows.
    pub fn poll(&mut self) -> Result<Status> {
        let exit = {
            let Some(child) = self.child.as_mut() else {
                return Ok(self.status);
            };
            match child
                .try_wait()
                .map_err(|error| launch_error(format!("waiting for the sidecar: {error}")))?
            {
                Some(exit) => exit,
                None => {
                    if self.status != Status::Running {
                        self.status = Status::Running;
                    }
                    return Ok(self.status);
                }
            }
        };

        self.last_exit = Some(exit);
        self.child = None;
        let now = Instant::now();
        while self
            .restarts
            .front()
            .is_some_and(|started| now.duration_since(*started) > self.config.restart_window)
        {
            self.restarts.pop_front();
        }

        if exit.success() {
            self.status = Status::Stopped;
            return Ok(self.status);
        }
        if (self.restarts.len() as u32) < self.config.max_restarts {
            self.restarts.push_back(now);
            warn!(?exit, port = ?self.port(), "sidecar exited; restarting");
            self.spawn()?;
            return Ok(self.status);
        }
        self.status = Status::Failed;
        warn!(?exit, port = ?self.port(), "sidecar restart budget exhausted");
        Ok(self.status)
    }

    /// SIGTERM the process group, then SIGKILL after the grace period.
    pub fn stop(&mut self) -> Result<()> {
        self.restarts.clear();
        let Some(mut child) = self.child.take() else {
            self.status = Status::Stopped;
            return Ok(());
        };
        info!(port = ?self.port(), pid = child.id(), "stopping the sidecar");
        #[cfg(unix)]
        signal_group(&child, libc::SIGTERM);
        #[cfg(not(unix))]
        let _ = child.kill();
        let deadline = Instant::now() + self.config.stop_grace;
        while Instant::now() < deadline {
            if child
                .try_wait()
                .map_err(|error| launch_error(format!("waiting for the sidecar: {error}")))?
                .is_some()
            {
                self.status = Status::Stopped;
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        #[cfg(unix)]
        signal_group(&child, libc::SIGKILL);
        let _ = child.kill();
        let _ = child.wait();
        self.status = Status::Stopped;
        Ok(())
    }

    /// A snapshot of the bounded stdout/stderr ring.
    pub fn logs(&self) -> Vec<String> {
        self.logs
            .lock()
            .map(|logs| logs.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn spawn(&mut self) -> Result<()> {
        let port = self.port().map(|port| port.to_string()).unwrap_or_default();
        let args: Vec<String> = self
            .spec
            .args
            .iter()
            .map(|arg| arg.replace("{port}", &port))
            .collect();
        let mut command = Command::new(&self.spec.program);
        command
            .args(&args)
            .envs(self.spec.env.iter().map(|(key, value)| (key, value)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(cwd) = &self.spec.cwd {
            command.current_dir(cwd);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }

        let mut child = command.spawn().map_err(|error| {
            launch_error(format!("starting {}: {error}", self.spec.program.display()))
        })?;
        let log_sink = match &self.config.log_file {
            Some(path) => {
                if let Some(parent) = path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                {
                    std::fs::create_dir_all(parent).map_err(|error| {
                        launch_error(format!(
                            "creating log directory {}: {error}",
                            parent.display()
                        ))
                    })?;
                }
                let file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .map_err(|error| {
                        launch_error(format!("opening log file {}: {error}", path.display()))
                    })?;
                Some(Arc::new(Mutex::new(file)))
            }
            None => None,
        };
        if let Some(stdout) = child.stdout.take() {
            spawn_log_reader(
                stdout,
                "out",
                self.logs.clone(),
                self.config.log_lines,
                log_sink.clone(),
            );
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_log_reader(
                stderr,
                "err",
                self.logs.clone(),
                self.config.log_lines,
                log_sink,
            );
        }
        info!(
            program = %self.spec.program.display(),
            port = ?self.port(),
            pid = child.id(),
            "supervised process started"
        );
        self.child = Some(child);
        self.status = Status::Running;
        self.started_at = Some(Instant::now());
        Ok(())
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn reserve_port() -> Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| launch_error(format!("reserving a sidecar port: {error}")))?;
    let port = listener
        .local_addr()
        .map_err(|error| launch_error(format!("reading the reserved port: {error}")))?
        .port();
    drop(listener);
    Ok(port)
}

fn spawn_log_reader(
    stream: impl Read + Send + 'static,
    label: &'static str,
    logs: Arc<Mutex<VecDeque<String>>>,
    capacity: usize,
    sink: Option<Arc<Mutex<std::fs::File>>>,
) {
    std::thread::spawn(move || {
        for line in BufReader::new(stream)
            .lines()
            .map_while(std::result::Result::ok)
        {
            let entry = format!("{label} {line}");
            if let Ok(mut logs) = logs.lock() {
                if logs.len() >= capacity {
                    logs.pop_front();
                }
                logs.push_back(entry.clone());
            }
            if let Some(sink) = &sink
                && let Ok(mut file) = sink.lock()
            {
                use std::io::Write as _;
                let _ = writeln!(file, "{entry}");
            }
        }
    });
}

#[cfg(unix)]
fn signal_group(child: &Child, signal: i32) {
    // The child was spawned with its own process group, so its pid is the pgid.
    unsafe {
        libc::kill(-(child.id() as i32), signal);
    }
}

#[cfg(unix)]
fn unix_connect(path: &Path, _timeout: Duration) -> bool {
    // A local socket either accepts immediately or refuses; a connect timeout is
    // not needed, and `UnixStream` has no connect_timeout to offer.
    std::os::unix::net::UnixStream::connect(path).is_ok()
}

#[cfg(not(unix))]
fn unix_connect(_path: &Path, _timeout: Duration) -> bool {
    false
}

fn launch_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::RuntimeLaunch, message.into())
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn build_sidecar() -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("sidecar.rs");
        std::fs::write(
            &source,
            r#"
use std::net::TcpListener;
use std::os::unix::net::UnixListener;
fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("tcp") => {
            let port: u16 = args.next().expect("a port").parse().expect("a number");
            let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind");
            println!("ready on {port}");
            for stream in listener.incoming() {
                drop(stream);
            }
        }
        Some("unix") => {
            let path = args.next().expect("a socket path");
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(&path).expect("bind");
            println!("ready on {path}");
            for stream in listener.incoming() {
                drop(stream);
            }
        }
        _ => std::process::exit(2),
    }
}
"#,
        )
        .unwrap();
        let program = directory.path().join("sidecar");
        let status = Command::new("rustc")
            .arg("--edition=2021")
            .arg("-o")
            .arg(&program)
            .arg(&source)
            .status()
            .expect("rustc");
        assert!(status.success(), "the test sidecar did not compile");
        (directory, program)
    }

    fn wait_for_log(supervisor: &Supervisor, needle: &str) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if supervisor.logs().iter().any(|line| line.contains(needle)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("no log line contained {needle}: {:?}", supervisor.logs());
    }

    #[test]
    fn a_sidecar_becomes_healthy_keeps_its_logs_and_stops() {
        let (_directory, program) = build_sidecar();
        let spec = LaunchSpec::new(program).arg("tcp").arg("{port}");
        let mut supervisor = Supervisor::new(
            spec,
            SupervisorConfig {
                max_restarts: 0,
                ..SupervisorConfig::default()
            },
        )
        .unwrap();

        supervisor.start().unwrap();
        let port = supervisor.port().expect("a TCP health check");
        assert!(port > 0);
        supervisor.wait_ready().unwrap();
        assert!(supervisor.health());
        wait_for_log(&supervisor, "ready on");

        supervisor.stop().unwrap();
        assert_eq!(supervisor.status(), Status::Stopped);
        assert!(!supervisor.health());
    }

    #[test]
    fn a_failing_sidecar_is_restarted_then_reported_failed() {
        let spec = LaunchSpec::new("/bin/sh").arg("-c").arg("exit 7");
        let mut supervisor = Supervisor::new(
            spec,
            SupervisorConfig {
                max_restarts: 1,
                restart_window: Duration::from_secs(5),
                ..SupervisorConfig::default()
            },
        )
        .unwrap();
        supervisor.start().unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut restarted = false;
        while Instant::now() < deadline {
            let status = supervisor.poll().unwrap();
            if status == Status::Failed {
                break;
            }
            if supervisor.last_exit().is_some() && status == Status::Running {
                restarted = true;
            }
            std::thread::sleep(Duration::from_millis(30));
        }

        assert!(restarted, "the first failure should restart once");
        assert_eq!(supervisor.status(), Status::Failed);
        assert_eq!(supervisor.last_exit().unwrap().code(), Some(7));
    }

    #[test]
    fn the_reserved_port_is_bindable_before_launch() {
        let spec = LaunchSpec::new("/bin/true");
        let supervisor = Supervisor::new(spec, SupervisorConfig::default()).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", supervisor.port().unwrap()));
        assert!(listener.is_ok(), "the reserved port is not bindable");
    }

    #[test]
    fn stopping_before_launch_is_a_no_op() {
        let spec = LaunchSpec::new("/bin/true");
        let mut supervisor = Supervisor::new(spec, SupervisorConfig::default()).unwrap();
        supervisor.stop().unwrap();
        assert_eq!(supervisor.status(), Status::Stopped);
    }

    #[test]
    fn a_unix_socket_sidecar_becomes_ready_and_stops() {
        let (directory, program) = build_sidecar();
        let socket = directory.path().join("robot.sock");
        let spec = LaunchSpec::new(program)
            .arg("unix")
            .arg(socket.to_string_lossy());
        let mut supervisor = Supervisor::unix(
            spec,
            socket.clone(),
            SupervisorConfig {
                max_restarts: 0,
                ..SupervisorConfig::default()
            },
        )
        .unwrap();
        assert_eq!(supervisor.port(), None);

        supervisor.start().unwrap();
        supervisor.wait_ready().unwrap();
        assert!(socket.exists());
        wait_for_log(&supervisor, "ready on");

        supervisor.stop().unwrap();
        assert_eq!(supervisor.status(), Status::Stopped);
        assert!(!supervisor.health());
    }
}
