use async_trait::async_trait;
use studio_core::{Error, Result};
use tokio::sync::{mpsc, watch};

use super::{ControlTransport, SessionInfo};

/// A transport whose other end is a test. `FakeHandle` writes lines the client
/// will read and observes the lines the client wrote, which is enough to pin
/// id correlation without a robot or a WebRTC stack.
pub struct FakeTransport {
    incoming: mpsc::UnboundedReceiver<Option<String>>,
    sent: watch::Sender<Vec<String>>,
}

#[derive(Clone)]
pub struct FakeHandle {
    incoming: mpsc::UnboundedSender<Option<String>>,
    sent: watch::Receiver<Vec<String>>,
}

impl FakeTransport {
    pub fn pair() -> (Self, FakeHandle) {
        let (incoming_tx, incoming) = mpsc::unbounded_channel();
        let (sent, sent_rx) = watch::channel(Vec::new());
        (
            Self { incoming, sent },
            FakeHandle {
                incoming: incoming_tx,
                sent: sent_rx,
            },
        )
    }
}

impl FakeHandle {
    pub fn push(&self, line: impl Into<String>) {
        let _ = self.incoming.send(Some(line.into()));
    }

    pub fn close(&self) {
        let _ = self.incoming.send(None);
    }

    pub async fn wait_sent(&self, count: usize) -> Vec<String> {
        let mut receiver = self.sent.clone();
        loop {
            let lines = receiver.borrow_and_update().clone();
            if lines.len() >= count {
                return lines;
            }
            if receiver.changed().await.is_err() {
                return receiver.borrow().clone();
            }
        }
    }

    pub fn sent(&self) -> Vec<String> {
        self.sent.borrow().clone()
    }
}

#[async_trait]
impl ControlTransport for FakeTransport {
    async fn open(&mut self) -> Result<SessionInfo> {
        Ok(SessionInfo::default())
    }

    async fn send(&mut self, line: &str) -> Result<()> {
        let mut lines = self.sent.borrow().clone();
        lines.push(line.to_owned());
        self.sent.send(lines).map_err(|_| Error::Closed)?;
        Ok(())
    }

    async fn recv(&mut self) -> Result<Option<String>> {
        Ok(self.incoming.recv().await.flatten())
    }

    async fn close(&mut self) -> Result<()> {
        Ok(())
    }
}
