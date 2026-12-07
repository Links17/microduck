/// Stable numeric codes the UI, logs and support can match on. The range says
/// where the failure came from; the exact value never changes once shipped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorCode {
    // 1000–1999 — transport
    TransportIo,
    TransportClosed,
    // 2000–2999 — protocol and RPC
    ProtocolMalformed,
    RpcTimeout,
    RpcRejected,
    // 3000–3999 — runtime components
    RuntimeManifest,
    RuntimeInstall,
    RuntimeChecksum,
    RuntimeDisk,
    RuntimeLaunch,
    // 4000–4999 — models and policies
    ModelInvalid,
    ModelMissingSlot,
    // 5000–5999 — training
    TrainingLaunch,
    TrainingJob,
    // 6000–6999 — workspace and UI
    WorkspaceState,
    // 7000–7999 — logging and telemetry
    LoggingInit,
    // 9000–9999 — internal
    Internal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorCategory {
    Transport,
    Protocol,
    Runtime,
    Model,
    Training,
    Workspace,
    Logging,
    Internal,
}

impl ErrorCode {
    pub const ALL: &'static [Self] = &[
        Self::TransportIo,
        Self::TransportClosed,
        Self::ProtocolMalformed,
        Self::RpcTimeout,
        Self::RpcRejected,
        Self::RuntimeManifest,
        Self::RuntimeInstall,
        Self::RuntimeChecksum,
        Self::RuntimeDisk,
        Self::RuntimeLaunch,
        Self::ModelInvalid,
        Self::ModelMissingSlot,
        Self::TrainingLaunch,
        Self::TrainingJob,
        Self::WorkspaceState,
        Self::LoggingInit,
        Self::Internal,
    ];

    pub const fn as_u32(self) -> u32 {
        match self {
            Self::TransportIo => 1001,
            Self::TransportClosed => 1002,
            Self::ProtocolMalformed => 2001,
            Self::RpcTimeout => 2002,
            Self::RpcRejected => 2003,
            Self::RuntimeManifest => 3001,
            Self::RuntimeInstall => 3002,
            Self::RuntimeChecksum => 3003,
            Self::RuntimeDisk => 3004,
            Self::RuntimeLaunch => 3005,
            Self::ModelInvalid => 4001,
            Self::ModelMissingSlot => 4002,
            Self::TrainingLaunch => 5001,
            Self::TrainingJob => 5002,
            Self::WorkspaceState => 6001,
            Self::LoggingInit => 7001,
            Self::Internal => 9001,
        }
    }

    pub const fn category(self) -> ErrorCategory {
        match self {
            Self::TransportIo | Self::TransportClosed => ErrorCategory::Transport,
            Self::ProtocolMalformed | Self::RpcTimeout | Self::RpcRejected => {
                ErrorCategory::Protocol
            }
            Self::RuntimeManifest
            | Self::RuntimeInstall
            | Self::RuntimeChecksum
            | Self::RuntimeDisk
            | Self::RuntimeLaunch => ErrorCategory::Runtime,
            Self::ModelInvalid | Self::ModelMissingSlot => ErrorCategory::Model,
            Self::TrainingLaunch | Self::TrainingJob => ErrorCategory::Training,
            Self::WorkspaceState => ErrorCategory::Workspace,
            Self::LoggingInit => ErrorCategory::Logging,
            Self::Internal => ErrorCategory::Internal,
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::TransportIo => "transport I/O failed",
            Self::TransportClosed => "transport closed",
            Self::ProtocolMalformed => "malformed protocol message",
            Self::RpcTimeout => "RPC request timed out",
            Self::RpcRejected => "RPC request rejected",
            Self::RuntimeManifest => "runtime manifest invalid",
            Self::RuntimeInstall => "runtime install failed",
            Self::RuntimeChecksum => "runtime checksum mismatch",
            Self::RuntimeDisk => "insufficient disk space",
            Self::RuntimeLaunch => "runtime launch failed",
            Self::ModelInvalid => "model invalid",
            Self::ModelMissingSlot => "model slot missing",
            Self::TrainingLaunch => "training launch failed",
            Self::TrainingJob => "training job failed",
            Self::WorkspaceState => "workspace state invalid",
            Self::LoggingInit => "logging initialization failed",
            Self::Internal => "internal error",
        }
    }
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_u32())
    }
}

/// One error type for the studio shell. Transport, RPC and runtime failures all
/// reach the same UI, so they keep one shape and one code table.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("transport closed")]
    Closed,
    #[error("request timed out: {0}")]
    Timeout(String),
    #[error("rpc error {code}: {message}")]
    Rpc { code: i64, message: String },
    #[error("logging initialization failed: {0}")]
    Logging(String),
    #[error("{message}")]
    Coded { code: ErrorCode, message: String },
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn message(value: impl Into<String>) -> Self {
        Self::Message(value.into())
    }

    pub fn from_display(value: impl std::fmt::Display) -> Self {
        Self::Message(value.to_string())
    }

    /// An adapter that already knows its category uses this instead of
    /// `Message`, which is reserved for internal failures.
    pub fn with_code(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::Coded {
            code,
            message: message.into(),
        }
    }

    /// The only place a variant becomes a stable code. New variants must add a
    /// code here and in `ErrorCode::ALL`, not invent one at the call site.
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Message(_) => ErrorCode::Internal,
            Self::Io(_) => ErrorCode::TransportIo,
            Self::Json(_) => ErrorCode::ProtocolMalformed,
            Self::Closed => ErrorCode::TransportClosed,
            Self::Timeout(_) => ErrorCode::RpcTimeout,
            Self::Rpc { .. } => ErrorCode::RpcRejected,
            Self::Logging(_) => ErrorCode::LoggingInit,
            Self::Coded { code, .. } => *code,
        }
    }

    /// What the UI shows and the log line starts with.
    pub fn coded(&self) -> String {
        format!("[{}] {}", self.code(), self)
    }
}

pub fn boxed(error: impl Into<Error>) -> Box<dyn std::error::Error + Send + Sync> {
    Box::new(error.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn codes_are_unique() {
        let codes: HashSet<u32> = ErrorCode::ALL.iter().map(|code| code.as_u32()).collect();
        assert_eq!(codes.len(), ErrorCode::ALL.len());
    }

    #[test]
    fn variants_map_to_their_range() {
        assert_eq!(Error::Closed.code(), ErrorCode::TransportClosed);
        assert_eq!(
            Error::Timeout("robot.state".into()).code(),
            ErrorCode::RpcTimeout
        );
        assert_eq!(
            Error::Rpc {
                code: -32601,
                message: "no such method".into()
            }
            .code(),
            ErrorCode::RpcRejected
        );
        assert_eq!(
            Error::message("boom").code().category(),
            ErrorCategory::Internal
        );
        assert_eq!(
            Error::with_code(ErrorCode::RuntimeManifest, "bad manifest").code(),
            ErrorCode::RuntimeManifest
        );
        assert_eq!(
            Error::Logging("cannot open file".into()).code(),
            ErrorCode::LoggingInit
        );
    }

    #[test]
    fn coded_message_prefixes_the_code() {
        let error = Error::Rpc {
            code: -32601,
            message: "no such method".into(),
        };
        assert_eq!(error.coded(), "[2003] rpc error -32601: no such method");
    }

    #[test]
    fn result_alias_accepts_io() {
        let error: Result<()> = Err(std::io::Error::other("boom").into());
        assert!(matches!(error, Err(Error::Io(_))));
    }
}
