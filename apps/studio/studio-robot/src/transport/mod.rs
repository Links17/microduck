mod fake;
mod unix;

#[cfg(feature = "webrtc")]
mod webrtc;

pub use fake::{FakeHandle, FakeTransport};
pub use unix::UnixTransport;
#[cfg(feature = "webrtc")]
pub use webrtc::WebRtcTransport;

use async_trait::async_trait;
use studio_core::Result;

/// Facts the session learned while opening. `rotate` is the camera quarter-turn
/// `media.video` promises, carried here so the UI does not need a constant.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionInfo {
    pub peer_id: Option<String>,
    pub api_version: Option<u32>,
    pub rotate: Option<u16>,
}

/// One way to carry `duck-ipc-proto`'s JSON-RPC lines. The transport does not
/// parse or correlate: `mediad` and `btd` are pipes, and the client owns ids.
#[async_trait]
pub trait ControlTransport: Send {
    async fn open(&mut self) -> Result<SessionInfo>;
    async fn send(&mut self, line: &str) -> Result<()>;
    async fn recv(&mut self) -> Result<Option<String>>;
    async fn close(&mut self) -> Result<()>;
}
