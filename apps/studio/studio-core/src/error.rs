/// Stable numeric codes the UI, logs and support can match on. The range says
/// where the failure came from; the exact value never changes once shipped.
#[repr(u16)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorCode {
    // 1000–1999 — transport
    TransportIo = 1001,
    TransportClosed = 1002,
    // 2000–2999 — protocol and RPC
    ProtocolMalformed = 2001,
    RpcTimeout = 2002,
    RpcRejected = 2003,
    // 3000–3999 — runtime components
    RuntimeManifest = 3001,
    RuntimeInstall = 3002,
    RuntimeChecksum = 3003,
    RuntimeDisk = 3004,
    RuntimeLaunch = 3005,
    // 4000–4999 — models and policies
    ModelInvalid = 4001,
    ModelMissingSlot = 4002,
    ModelExport = 4003,
    ModelPublish = 4004,
    // 5000–5999 — training
    TrainingLaunch = 5001,
    TrainingJob = 5002,
    // 6000–6999 — workspace and UI
    WorkspaceState = 6001,
    WorkspaceRequest = 6002,
    WorkspaceNoSession = 6003,
    // 7000–7999 — logging and telemetry
    LoggingInit = 7001,
    // 9000–9999 — internal
    Internal = 9001,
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

const DESCRIPTIONS: &[(ErrorCode, &str)] = &[
    (ErrorCode::TransportIo, "transport I/O failed"),
    (ErrorCode::TransportClosed, "transport closed"),
    (ErrorCode::ProtocolMalformed, "malformed protocol message"),
    (ErrorCode::RpcTimeout, "RPC request timed out"),
    (ErrorCode::RpcRejected, "RPC request rejected"),
    (ErrorCode::RuntimeManifest, "runtime manifest invalid"),
    (ErrorCode::RuntimeInstall, "runtime install failed"),
    (ErrorCode::RuntimeChecksum, "runtime checksum mismatch"),
    (ErrorCode::RuntimeDisk, "insufficient disk space"),
    (ErrorCode::RuntimeLaunch, "runtime launch failed"),
    (ErrorCode::ModelInvalid, "model invalid"),
    (ErrorCode::ModelMissingSlot, "model slot missing"),
    (ErrorCode::ModelExport, "model export failed"),
    (ErrorCode::ModelPublish, "model publish failed"),
    (ErrorCode::TrainingLaunch, "training launch failed"),
    (ErrorCode::TrainingJob, "training job failed"),
    (ErrorCode::WorkspaceState, "workspace state invalid"),
    (ErrorCode::WorkspaceRequest, "workspace request invalid"),
    (ErrorCode::WorkspaceNoSession, "no robot session"),
    (ErrorCode::LoggingInit, "logging initialization failed"),
    (ErrorCode::Internal, "internal error"),
];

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
        Self::ModelExport,
        Self::ModelPublish,
        Self::TrainingLaunch,
        Self::TrainingJob,
        Self::WorkspaceState,
        Self::WorkspaceRequest,
        Self::WorkspaceNoSession,
        Self::LoggingInit,
        Self::Internal,
    ];

    pub const fn as_u32(self) -> u32 {
        self as u32
    }

    pub const fn category(self) -> ErrorCategory {
        match self.as_u32() / 1000 {
            1 => ErrorCategory::Transport,
            2 => ErrorCategory::Protocol,
            3 => ErrorCategory::Runtime,
            4 => ErrorCategory::Model,
            5 => ErrorCategory::Training,
            6 => ErrorCategory::Workspace,
            7 => ErrorCategory::Logging,
            _ => ErrorCategory::Internal,
        }
    }

    pub fn description(self) -> &'static str {
        DESCRIPTIONS
            .iter()
            .find(|(code, _)| *code == self)
            .map(|(_, description)| *description)
            .unwrap_or("unknown error")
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
    fn published_codes_are_stable() {
        let actual: Vec<u32> = ErrorCode::ALL.iter().map(|code| code.as_u32()).collect();
        assert_eq!(
            actual,
            [
                1001, 1002, 2001, 2002, 2003, 3001, 3002, 3003, 3004, 3005, 4001, 4002, 4003, 4004,
                5001, 5002, 6001, 6002, 6003, 7001, 9001,
            ]
        );
    }

    #[test]
    fn every_code_has_a_description() {
        for code in ErrorCode::ALL {
            assert_ne!(
                code.description(),
                "unknown error",
                "{code} has no description"
            );
        }
    }

    #[test]
    fn descriptions_are_the_published_wording() {
        let expected = [
            (ErrorCode::TransportIo, "transport I/O failed"),
            (ErrorCode::TransportClosed, "transport closed"),
            (ErrorCode::ProtocolMalformed, "malformed protocol message"),
            (ErrorCode::RpcTimeout, "RPC request timed out"),
            (ErrorCode::RpcRejected, "RPC request rejected"),
            (ErrorCode::RuntimeManifest, "runtime manifest invalid"),
            (ErrorCode::RuntimeInstall, "runtime install failed"),
            (ErrorCode::RuntimeChecksum, "runtime checksum mismatch"),
            (ErrorCode::RuntimeDisk, "insufficient disk space"),
            (ErrorCode::RuntimeLaunch, "runtime launch failed"),
            (ErrorCode::ModelInvalid, "model invalid"),
            (ErrorCode::ModelMissingSlot, "model slot missing"),
            (ErrorCode::ModelExport, "model export failed"),
            (ErrorCode::ModelPublish, "model publish failed"),
            (ErrorCode::TrainingLaunch, "training launch failed"),
            (ErrorCode::TrainingJob, "training job failed"),
            (ErrorCode::WorkspaceState, "workspace state invalid"),
            (ErrorCode::WorkspaceRequest, "workspace request invalid"),
            (ErrorCode::WorkspaceNoSession, "no robot session"),
            (ErrorCode::LoggingInit, "logging initialization failed"),
            (ErrorCode::Internal, "internal error"),
        ];
        for (code, description) in expected {
            assert_eq!(code.description(), description, "{code}");
        }
    }

    #[test]
    fn categories_follow_the_code_range() {
        let expected = [
            (ErrorCode::TransportIo, ErrorCategory::Transport),
            (ErrorCode::TransportClosed, ErrorCategory::Transport),
            (ErrorCode::ProtocolMalformed, ErrorCategory::Protocol),
            (ErrorCode::RpcTimeout, ErrorCategory::Protocol),
            (ErrorCode::RpcRejected, ErrorCategory::Protocol),
            (ErrorCode::RuntimeManifest, ErrorCategory::Runtime),
            (ErrorCode::RuntimeInstall, ErrorCategory::Runtime),
            (ErrorCode::RuntimeChecksum, ErrorCategory::Runtime),
            (ErrorCode::RuntimeDisk, ErrorCategory::Runtime),
            (ErrorCode::RuntimeLaunch, ErrorCategory::Runtime),
            (ErrorCode::ModelInvalid, ErrorCategory::Model),
            (ErrorCode::ModelMissingSlot, ErrorCategory::Model),
            (ErrorCode::ModelExport, ErrorCategory::Model),
            (ErrorCode::ModelPublish, ErrorCategory::Model),
            (ErrorCode::TrainingLaunch, ErrorCategory::Training),
            (ErrorCode::TrainingJob, ErrorCategory::Training),
            (ErrorCode::WorkspaceState, ErrorCategory::Workspace),
            (ErrorCode::WorkspaceRequest, ErrorCategory::Workspace),
            (ErrorCode::WorkspaceNoSession, ErrorCategory::Workspace),
            (ErrorCode::LoggingInit, ErrorCategory::Logging),
            (ErrorCode::Internal, ErrorCategory::Internal),
        ];
        for (code, category) in expected {
            assert_eq!(code.category(), category, "{code}");
        }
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
