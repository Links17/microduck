use std::path::{Path, PathBuf};

use async_trait::async_trait;
use studio_core::{Error, Result};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tracing::debug;

use super::{ControlTransport, SessionInfo};

/// The board's own transport, for development on the robot or in `duck-body`
/// containers. Remote clients use WebRTC; this is the shortest path to the same
/// `duck-ipc-proto` lines.
pub struct UnixTransport {
    path: PathBuf,
    reader: Option<BufReader<OwnedReadHalf>>,
    writer: Option<OwnedWriteHalf>,
}

impl UnixTransport {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().to_path_buf(),
            reader: None,
            writer: None,
        }
    }
}

#[async_trait]
impl ControlTransport for UnixTransport {
    async fn open(&mut self) -> Result<SessionInfo> {
        debug!(path = %self.path.display(), "connecting to robot socket");
        let stream = UnixStream::connect(&self.path).await?;
        let (read, write) = stream.into_split();
        self.reader = Some(BufReader::new(read));
        self.writer = Some(write);
        debug!("robot socket connected");
        Ok(SessionInfo::default())
    }

    async fn send(&mut self, line: &str) -> Result<()> {
        let writer = self.writer.as_mut().ok_or(Error::Closed)?;
        writer.write_all(line.as_bytes()).await?;
        writer.write_all(b"\n").await?;
        writer.flush().await?;
        Ok(())
    }

    async fn recv(&mut self) -> Result<Option<String>> {
        let reader = self.reader.as_mut().ok_or(Error::Closed)?;
        loop {
            let mut buffer = String::new();
            if reader.read_line(&mut buffer).await? == 0 {
                return Ok(None);
            }
            let line = buffer.trim_end_matches(['\r', '\n']);
            if !line.is_empty() {
                return Ok(Some(line.to_owned()));
            }
        }
    }

    async fn close(&mut self) -> Result<()> {
        debug!("closing robot socket");
        self.reader = None;
        self.writer = None;
        Ok(())
    }
}
