//! An authenticated OpenSSH control connection reused by the training commands.
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};
use studio_core::{Error, ErrorCode, Result};

fn failure(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::TrainingLaunch, message.into())
}

fn socket_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".microduck/ssh")
}

pub(crate) fn args(host: &str) -> Vec<String> {
    let mut args = vec![
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ConnectTimeout=15".into(),
    ];
    if host.starts_with("ssh://") {
        args.extend([
            "-o".into(),
            format!("ControlPath=\"{}/%C\"", socket_dir().display()),
        ]);
    }
    args.extend(["--".into(), host.into()]);
    args
}

fn endpoint(address: &str, port: u16, user: &str) -> Result<String> {
    let address = address.trim();
    let user = user.trim();
    let valid_name = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    if port == 0 || !valid_name(user) {
        return Err(failure("invalid SSH port or user"));
    }
    let host = if let Ok(ip) = address
        .trim_matches(['[', ']'])
        .parse::<std::net::Ipv6Addr>()
    {
        format!("[{ip}]")
    } else if valid_name(address) {
        address.to_owned()
    } else {
        return Err(failure("invalid SSH server address"));
    };
    Ok(format!("ssh://{user}@{host}:{port}"))
}

#[cfg(unix)]
pub fn connect(
    address: &str,
    port: u16,
    user: &str,
    password: String,
    remember: bool,
) -> Result<String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let endpoint = endpoint(address, port, user)?;
    let dir = socket_dir();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| failure(e.to_string()))?;
    #[cfg(target_os = "macos")]
    let password = if password.is_empty() && remember {
        security_framework::passwords::get_generic_password("Microduck Studio Training", &endpoint)
            .ok()
            .and_then(|p| String::from_utf8(p).ok())
            .unwrap_or_default()
    } else {
        password
    };
    let prompt = tempfile::tempdir_in(&dir).map_err(|e| failure(e.to_string()))?;
    let socket = prompt.path().join("prompt");
    let listener =
        std::os::unix::net::UnixListener::bind(&socket).map_err(|e| failure(e.to_string()))?;
    let mut helper =
        tempfile::NamedTempFile::new_in(prompt.path()).map_err(|e| failure(e.to_string()))?;
    helper
        .write_all(b"#!/bin/sh\nexec nc -U \"$STUDIO_PROMPT_SOCKET\" < /dev/null\n")
        .map_err(|e| failure(e.to_string()))?;
    std::fs::set_permissions(helper.path(), std::fs::Permissions::from_mode(0o700))
        .map_err(|e| failure(e.to_string()))?;
    let helper = helper.into_temp_path();
    let result = std::thread::scope(|scope| {
        // The control master can outlive this call. Keep its password out of its environment.
        let responder = scope.spawn(|| {
            if let Ok((mut client, _)) = listener.accept() {
                let _ = writeln!(client, "{password}");
            }
        });
        let result = Command::new("ssh")
            .args([
                "-o",
                "ControlMaster=auto",
                "-o",
                "ControlPersist=15m",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-o",
                "NumberOfPasswordPrompts=1",
                "-o",
            ])
            .arg(format!("ControlPath=\"{}/%C\"", dir.display()))
            .arg("-o")
            .arg(format!(
                "UserKnownHostsFile=\"{}/known_hosts\"",
                dir.display()
            ))
            .args(["--", &endpoint, "true"])
            .env("SSH_ASKPASS", &helper)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("DISPLAY", "studio")
            .env("STUDIO_PROMPT_SOCKET", &socket)
            .stdin(Stdio::null())
            .output();
        // Key-based authentication and an existing master do not invoke askpass.
        let _ = std::os::unix::net::UnixStream::connect(&socket);
        responder
            .join()
            .map_err(|_| failure("SSH password prompt failed"))?;
        result.map_err(|e| failure(e.to_string()))
    })?;
    if !result.status.success() {
        return Err(failure(
            String::from_utf8_lossy(&result.stderr).trim().to_owned(),
        ));
    }
    #[cfg(target_os = "macos")]
    if remember && !password.is_empty() {
        security_framework::passwords::set_generic_password(
            "Microduck Studio Training",
            &endpoint,
            password.as_bytes(),
        )
        .map_err(|e| failure(e.to_string()))?;
    } else if !remember
        && let Err(e) = security_framework::passwords::delete_generic_password(
            "Microduck Studio Training",
            &endpoint,
        )
        && e.code() != -25300
    {
        return Err(failure(e.to_string()));
    }
    Ok(endpoint)
}

#[cfg(not(unix))]
pub fn connect(_: &str, _: u16, _: &str, _: String, _: bool) -> Result<String> {
    Err(failure("managed SSH connections require Unix"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_identify_the_remote_port_without_entering_command_arguments() {
        assert_eq!(
            endpoint("::1", 2222, "duck").unwrap(),
            "ssh://duck@[::1]:2222"
        );
        assert!(endpoint("other host", 22, "duck").is_err());
        assert!(endpoint("localhost", 22, "-oProxyCommand=x").is_err());
        assert!(endpoint("localhost", 0, "duck").is_err());
    }
    #[cfg(unix)]
    #[test]
    #[ignore = "needs a loopback password-authenticated SSH fixture"]
    fn connects_on_a_custom_port_and_reuses_the_connection_without_a_password() {
        let port = std::env::var("STUDIO_SSH_FIXTURE_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let host = connect("127.0.0.1", port, "studio", "demo".into(), false).unwrap();
        let status = Command::new("ssh")
            .args(args(&host))
            .arg("true")
            .status()
            .unwrap();
        assert!(status.success());
    }
}
