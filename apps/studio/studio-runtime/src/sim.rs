//! Start and stop the two halves of the simulation twin.
//!
//! The studio does not simulate physics. It starts the repository's MuJoCo body
//! (`duck-body`, from the training repository) and the real `robotd` with
//! `--sim`, then talks to the daemon over its Unix socket exactly as it talks to
//! a robot. The body port is reserved here and handed to the daemon, so two
//! simulations on one machine do not collide.
//!
//! Ordering matters in one direction: the body is up before the daemon, so the
//! daemon's first sensor read succeeds. A failure on either half stops both, and
//! a failed start leaves no process behind.

use std::path::{Path, PathBuf};

use studio_core::{Error, ErrorCode, Result};
use tracing::info;

use crate::supervisor::{LaunchSpec, Status, Supervisor, SupervisorConfig};

/// What to launch. The daemon gets the body's port and the socket path at
/// construction time, after the port has been reserved.
pub struct SimulationSpec {
    pub body: LaunchSpec,
    pub socket: PathBuf,
    pub config: SupervisorConfig,
}

/// Where the running halves can be reached.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SimulationFacts {
    pub body_port: u16,
    pub socket: PathBuf,
}

/// The last observed state of each half.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SimulationStatus {
    pub body: Status,
    pub robot: Status,
}

/// The bounded log rings of each half.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SimulationLogs {
    pub body: Vec<String>,
    pub robot: Vec<String>,
}

pub struct Simulation {
    body: Supervisor,
    robot: Supervisor,
    socket: PathBuf,
}

impl Simulation {
    /// Reserve the body port, then build the daemon specification around it.
    /// Nothing is launched until [`start`](Self::start).
    pub fn new(spec: SimulationSpec, robot: impl FnOnce(u16, &Path) -> LaunchSpec) -> Result<Self> {
        let robot_config = spec.config.clone();
        let body = Supervisor::new(spec.body, spec.config)?;
        let body_port = body
            .port()
            .ok_or_else(|| launch_error("the simulated body needs a TCP port"))?;
        let robot_spec = robot(body_port, &spec.socket);
        let robot = Supervisor::unix(robot_spec, spec.socket.clone(), robot_config)?;
        Ok(Self {
            body,
            robot,
            socket: spec.socket,
        })
    }

    /// Start the body, wait for it, then start and wait for the daemon. A
    /// failure stops anything this call started.
    pub fn start(&mut self) -> Result<SimulationFacts> {
        if let Err(error) = self.start_halves() {
            let _ = self.stop();
            return Err(error);
        }
        let facts = self.facts();
        info!(
            body_port = facts.body_port,
            socket = %facts.socket.display(),
            "simulation started"
        );
        Ok(facts)
    }

    fn start_halves(&mut self) -> Result<()> {
        self.body.start()?;
        self.body.wait_ready()?;
        self.robot.start()?;
        self.robot.wait_ready()
    }

    /// Stop the daemon before the body it reads from. Safe when only one half
    /// is running.
    pub fn stop(&mut self) -> Result<()> {
        let robot = self.robot.stop();
        let body = self.body.stop();
        robot.and(body)
    }

    /// Reap both children and let the supervisor restart a crash within budget.
    pub fn poll(&mut self) -> Result<SimulationStatus> {
        Ok(SimulationStatus {
            body: self.body.poll()?,
            robot: self.robot.poll()?,
        })
    }

    pub fn status(&mut self) -> Result<SimulationStatus> {
        self.poll()
    }

    pub fn body_health(&self) -> bool {
        self.body.health()
    }

    pub fn robot_health(&self) -> bool {
        self.robot.health()
    }

    pub fn body_status(&self) -> Status {
        self.body.status()
    }

    pub fn robot_status(&self) -> Status {
        self.robot.status()
    }

    pub fn facts(&self) -> SimulationFacts {
        SimulationFacts {
            body_port: self.body.port().unwrap_or_default(),
            socket: self.socket.clone(),
        }
    }

    pub fn logs(&self) -> SimulationLogs {
        SimulationLogs {
            body: self.body.logs(),
            robot: self.robot.logs(),
        }
    }
}

impl Drop for Simulation {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn launch_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::RuntimeLaunch, message.into())
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::process::Command;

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
            println!("body ready on {port}");
            for stream in listener.incoming() {
                drop(stream);
            }
        }
        Some("unix") => {
            let path = args.next().expect("a socket path");
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(&path).expect("bind");
            println!("robotd ready on {path}");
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

    fn config() -> SupervisorConfig {
        SupervisorConfig {
            max_restarts: 0,
            ready_timeout: std::time::Duration::from_secs(5),
            ..SupervisorConfig::default()
        }
    }

    #[test]
    fn both_halves_start_on_reserved_paths_and_stop_together() {
        let (directory, program) = build_sidecar();
        let socket = directory.path().join("robot.sock");
        let robot_program = program.clone();
        let mut sim = Simulation::new(
            SimulationSpec {
                body: LaunchSpec::new(&program).arg("tcp").arg("{port}"),
                socket: socket.clone(),
                config: config(),
            },
            move |port, socket| {
                LaunchSpec::new(&robot_program)
                    .arg("unix")
                    .arg(socket.to_string_lossy())
                    .arg("--sim")
                    .arg(format!("127.0.0.1:{port}"))
            },
        )
        .unwrap();

        let facts = sim.start().unwrap();
        assert!(facts.body_port > 0);
        assert_eq!(facts.socket, socket);
        assert!(socket.exists());
        assert!(sim.body_health());
        assert!(sim.robot_health());
        assert_eq!(sim.status().unwrap().robot, Status::Running);

        sim.stop().unwrap();
        assert_eq!(sim.body_status(), Status::Stopped);
        assert_eq!(sim.robot_status(), Status::Stopped);
        assert!(!sim.body_health());
        assert!(!sim.robot_health());
    }

    #[test]
    fn a_daemon_that_cannot_start_stops_the_body_again() {
        let (directory, program) = build_sidecar();
        let socket = directory.path().join("robot.sock");
        let mut sim = Simulation::new(
            SimulationSpec {
                body: LaunchSpec::new(&program).arg("tcp").arg("{port}"),
                socket,
                config: config(),
            },
            |_, _| LaunchSpec::new("/nonexistent/robotd"),
        )
        .unwrap();

        let error = sim.start().unwrap_err();
        assert_eq!(error.code(), ErrorCode::RuntimeLaunch);
        assert_eq!(sim.body_status(), Status::Stopped);
        assert!(!sim.body_health());
    }

    #[test]
    fn stopping_an_unstarted_simulation_is_a_no_op() {
        let (directory, program) = build_sidecar();
        let socket = directory.path().join("robot.sock");
        let mut sim = Simulation::new(
            SimulationSpec {
                body: LaunchSpec::new(program).arg("tcp").arg("{port}"),
                socket,
                config: config(),
            },
            |_, _| LaunchSpec::new("/bin/true"),
        )
        .unwrap();
        sim.stop().unwrap();
        assert_eq!(sim.body_status(), Status::Stopped);
        assert_eq!(sim.robot_status(), Status::Stopped);
    }
}
