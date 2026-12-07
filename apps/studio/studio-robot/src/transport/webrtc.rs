//! A LAN WebRTC transport for the robot's `control` datachannel.
//!
//! This is a **spike**, gated behind the `webrtc` feature. It speaks the local
//! signalling protocol `mediad` runs in-process ([`docs/design/remote-webrtc.md`]),
//! answers the producer's SDP offer, and rides the `control` data channel
//! as one JSON-RPC line per text frame.
//!
//! What is deliberately small:
//!
//! - One producer, chosen from `list`. The LAN case has exactly one.
//! - The robot offers the `control` channel; we only accept it. That matches
//!   `mediad`, which creates the channel before it generates the offer.
//! - No TURN. Host candidates on the LAN are the whole point.
//!
//! [`docs/design/remote-webrtc.md`]: ../../../../docs/design/remote-webrtc.md

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use studio_core::{Error, ErrorCode, Result};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until, timeout_at};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tracing::{debug, info, warn};
use webrtc::api::APIBuilder;
use webrtc::api::media_engine::MediaEngine;
use webrtc::data_channel::RTCDataChannel;
use webrtc::ice_transport::ice_candidate::{RTCIceCandidate, RTCIceCandidateInit};
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

use super::{ControlTransport, SessionInfo};

/// `webrtcsink`'s signalling server default, from `remote-webrtc.md` §3.
pub const DEFAULT_PORT: u16 = 8443;

/// The name `mediad` gives the reliable, ordered channel the control API rides.
const CONTROL_LABEL: &str = "control";

/// A LAN handshake is a handful of round trips. Anything longer is a robot
/// whose pipeline never reached PLAYING, and waiting forever helps nobody.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// ICE/DTLS between two machines on the same switch completes in well under
/// this; the margin is for a debug build on a busy laptop.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;
type WsSink = SplitSink<WsStream, Message>;
type WsSource = SplitStream<WsStream>;
type SharedSink = Arc<Mutex<WsSink>>;

/// One WebRTC session carrying the robot's `control` datachannel.
///
/// `open` performs the whole signalling handshake and returns once the
/// datachannel is open, so the caller never sees a half-connected transport.
pub struct WebRtcTransport {
    signalling_url: String,
    session_id: Option<String>,
    control: Option<Arc<RTCDataChannel>>,
    incoming: Option<mpsc::UnboundedReceiver<Option<String>>>,
    peer_connection: Option<Arc<RTCPeerConnection>>,
    reader: Option<JoinHandle<()>>,
    writer: Option<SharedSink>,
}

impl WebRtcTransport {
    /// The robot's host, or a full `ws://` URL for a non-default port.
    ///
    /// `new("duck.local")` connects to `ws://duck.local:8443`; a value that
    /// already contains `://` is used unchanged.
    pub fn new(robot: impl Into<String>) -> Self {
        let robot = robot.into();
        let signalling_url = if robot.contains("://") {
            robot
        } else {
            format!("ws://{robot}:{DEFAULT_PORT}")
        };
        Self {
            signalling_url,
            session_id: None,
            control: None,
            incoming: None,
            peer_connection: None,
            reader: None,
            writer: None,
        }
    }

    /// The URL this transport will dial, with the default port filled in.
    pub fn signalling_url(&self) -> &str {
        &self.signalling_url
    }
}

/// Pin rustls to ring before the first DTLS handshake.
///
/// A workspace build can enable another crate's `aws-lc-rs` feature alongside
/// `webrtc`'s `ring`, and rustls then refuses to choose.
fn install_crypto_provider() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[async_trait]
impl ControlTransport for WebRtcTransport {
    async fn open(&mut self) -> Result<SessionInfo> {
        install_crypto_provider();
        // Idempotent: a second open replaces the first rather than leaking it.
        if self.control.is_some() {
            self.close().await?;
        }

        info!(url = %self.signalling_url, "connecting to the robot's WebRTC signalling server");
        let (socket, _response) = tokio_tungstenite::connect_async(&self.signalling_url)
            .await
            .map_err(|error| {
                Error::with_code(
                    ErrorCode::TransportIo,
                    format!(
                        "{}: signalling connect failed: {error}",
                        self.signalling_url
                    ),
                )
            })?;
        let (sink, source) = socket.split();
        let writer = Arc::new(Mutex::new(sink));

        let opened = handshake(&self.signalling_url, Arc::clone(&writer), source).await?;

        info!(
            peer_id = opened.info.peer_id.as_deref().unwrap_or("unknown"),
            api_version = opened.info.api_version,
            rotate = opened.info.rotate,
            "webrtc control channel open"
        );

        self.writer = Some(writer);
        self.session_id = Some(opened.session_id);
        self.control = Some(opened.control);
        self.incoming = Some(opened.incoming);
        self.peer_connection = Some(opened.peer_connection);
        self.reader = Some(opened.reader);
        Ok(opened.info)
    }

    async fn send(&mut self, line: &str) -> Result<()> {
        let control = self.control.as_ref().ok_or(Error::Closed)?;
        control
            .send_text(line.to_owned())
            .await
            .map_err(|error| webrtc_error("send", error))?;
        debug!(bytes = line.len(), "webrtc control send");
        Ok(())
    }

    async fn recv(&mut self) -> Result<Option<String>> {
        let incoming = self.incoming.as_mut().ok_or(Error::Closed)?;
        // The inner `None` is an `on_close` from the data channel; the outer
        // one means every sender was dropped, which is the same closure.
        Ok(incoming.recv().await.flatten())
    }

    async fn close(&mut self) -> Result<()> {
        if let Some(control) = self.control.take() {
            let _ = control.close().await;
        }
        if let (Some(writer), Some(session_id)) = (&self.writer, &self.session_id) {
            let envelope = json!({ "type": "endSession", "sessionId": session_id });
            if let Err(error) = send_json(writer, envelope).await {
                debug!(error = %error.coded(), "could not tell the robot the session ended");
            }
        }
        if let Some(peer_connection) = self.peer_connection.take()
            && let Err(error) = peer_connection.close().await
        {
            warn!(error = %error, "closing the peer connection failed");
        }
        if let Some(reader) = self.reader.take() {
            reader.abort();
        }
        if let Some(writer) = self.writer.take() {
            let mut sink = writer.lock().await;
            let _ = sink.close().await;
        }
        self.incoming = None;
        self.session_id = None;
        debug!("webrtc transport closed");
        Ok(())
    }
}

/// What a completed handshake produced, assembled only after the data channel
/// is open so a failure leaves the transport closed.
struct Opened {
    info: SessionInfo,
    session_id: String,
    control: Arc<RTCDataChannel>,
    incoming: mpsc::UnboundedReceiver<Option<String>>,
    peer_connection: Arc<RTCPeerConnection>,
    reader: JoinHandle<()>,
}

/// The signalling exchange that happens before a peer connection exists.
struct Signalling {
    state: Handshake,
    session_id: String,
    offer: String,
    pending_ice: Vec<IceCandidate>,
}

async fn handshake(url: &str, writer: SharedSink, mut source: WsSource) -> Result<Opened> {
    let Signalling {
        state,
        session_id,
        offer,
        pending_ice,
    } = run_signalling(url, &writer, &mut source).await?;
    let (peer_connection, control, incoming) =
        build_peer_connection(&writer, &session_id, offer, pending_ice, &mut source).await?;
    let reader = spawn_signalling_reader(source, Arc::clone(&peer_connection), url.to_owned());
    Ok(Opened {
        info: state.info(),
        session_id,
        control,
        incoming,
        peer_connection,
        reader,
    })
}

async fn run_signalling(
    url: &str,
    writer: &SharedSink,
    source: &mut WsSource,
) -> Result<Signalling> {
    let mut state = Handshake::default();
    let mut pending_ice = Vec::new();
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;

    let (session_id, offer) = loop {
        let raw = read_handshake_message(source, url, deadline).await?;
        let step = state.on_message(parse_signalling(&raw)?)?;
        if let Some(negotiation) = apply_step(step, writer, &mut pending_ice, url).await? {
            break negotiation;
        }
    };
    Ok(Signalling {
        state,
        session_id,
        offer,
        pending_ice,
    })
}

async fn build_peer_connection(
    writer: &SharedSink,
    session_id: &str,
    offer: String,
    pending_ice: Vec<IceCandidate>,
    source: &mut WsSource,
) -> Result<(
    Arc<RTCPeerConnection>,
    Arc<RTCDataChannel>,
    mpsc::UnboundedReceiver<Option<String>>,
)> {
    let mut media_engine = MediaEngine::default();
    // `webrtcsink` offers a video m-line bundled with the application m-line.
    // Registering codecs lets the answer accept both; no track is attached, so
    // the video is received and dropped. Rejecting it would depend on how the
    // answerer rewrites the BUNDLE group, which is not worth the risk here.
    media_engine
        .register_default_codecs()
        .map_err(|error| webrtc_error("register codecs", error))?;
    let api = APIBuilder::new().with_media_engine(media_engine).build();
    let peer_connection = api
        .new_peer_connection(RTCConfiguration::default())
        .await
        .map_err(|error| webrtc_error("create peer connection", error))?;
    let peer_connection = Arc::new(peer_connection);

    let (control_tx, mut control_rx) = mpsc::unbounded_channel::<Arc<RTCDataChannel>>();
    let (incoming_tx, incoming) = mpsc::unbounded_channel::<Option<String>>();
    install_data_channel_handler(&peer_connection, control_tx, incoming_tx);
    install_ice_handler(&peer_connection, Arc::clone(writer), session_id.to_owned());

    let control = negotiate(
        &peer_connection,
        writer,
        session_id,
        offer,
        pending_ice,
        source,
        &mut control_rx,
    )
    .await;
    match control {
        Ok(control) => Ok((peer_connection, control, incoming)),
        Err(error) => {
            let _ = peer_connection.close().await;
            Err(error)
        }
    }
}

async fn read_handshake_message(
    source: &mut WsSource,
    url: &str,
    deadline: Instant,
) -> Result<String> {
    match timeout_at(deadline, read_next_text(source)).await {
        Err(_) => Err(Error::with_code(
            ErrorCode::TransportIo,
            format!("{url}: signalling handshake timed out after {HANDSHAKE_TIMEOUT:?}"),
        )),
        Ok(Ok(Some(raw))) => Ok(raw),
        Ok(Ok(None)) => Err(Error::with_code(
            ErrorCode::TransportClosed,
            format!("{url}: signalling closed during the handshake"),
        )),
        Ok(Err(error)) => Err(error),
    }
}

async fn apply_step(
    step: Step,
    writer: &SharedSink,
    pending_ice: &mut Vec<IceCandidate>,
    url: &str,
) -> Result<Option<(String, String)>> {
    match step {
        Step::None => Ok(None),
        Step::SendList => {
            send_json(writer, json!({ "type": "list" })).await?;
            Ok(None)
        }
        Step::StartSession { peer_id } => {
            info!(producer = %peer_id, "asking the robot's producer for a session");
            send_json(writer, json!({ "type": "startSession", "peerId": peer_id })).await?;
            Ok(None)
        }
        Step::RemoteIce { candidate } => {
            pending_ice.push(candidate);
            Ok(None)
        }
        Step::Ended { reason } => Err(Error::with_code(
            ErrorCode::TransportClosed,
            format!(
                "{url}: signalling ended the session before it started: {}",
                reason.as_deref().unwrap_or("no reason given")
            ),
        )),
        Step::Negotiate { session_id, offer } => Ok(Some((session_id, offer))),
    }
}

/// Set the robot's offer, answer it, and wait for the `control` channel to open.
///
/// Remote ICE candidates are read off the socket throughout: the robot starts
/// trickling them as soon as it has a session, and they must not sit behind
/// our wait for the datachannel.
async fn negotiate(
    peer_connection: &Arc<RTCPeerConnection>,
    writer: &SharedSink,
    session_id: &str,
    offer: String,
    pending_ice: Vec<IceCandidate>,
    source: &mut WsSource,
    control_rx: &mut mpsc::UnboundedReceiver<Arc<RTCDataChannel>>,
) -> Result<Arc<RTCDataChannel>> {
    let offer = RTCSessionDescription::offer(offer).map_err(|error| {
        Error::with_code(
            ErrorCode::ProtocolMalformed,
            format!("the robot's SDP offer was rejected: {error}"),
        )
    })?;
    peer_connection
        .set_remote_description(offer)
        .await
        .map_err(|error| webrtc_error("set remote description", error))?;

    for candidate in pending_ice {
        add_remote_ice(peer_connection, candidate).await;
    }

    let answer = peer_connection
        .create_answer(None)
        .await
        .map_err(|error| webrtc_error("create answer", error))?;
    let answer_sdp = answer.sdp.clone();
    peer_connection
        .set_local_description(answer)
        .await
        .map_err(|error| webrtc_error("set local description", error))?;

    send_json(
        writer,
        json!({
            "type": "peer",
            "sessionId": session_id,
            "sdp": { "type": "answer", "sdp": answer_sdp },
        }),
    )
    .await?;

    let deadline = Instant::now() + CONTROL_TIMEOUT;
    loop {
        tokio::select! {
            opened = control_rx.recv() => {
                return opened.ok_or_else(|| {
                    Error::with_code(
                        ErrorCode::TransportClosed,
                        "the data channel was accepted without ever opening",
                    )
                });
            }
            message = read_next_text(source) => {
                let Some(raw) = message? else {
                    return Err(Error::with_code(
                        ErrorCode::TransportClosed,
                        "signalling closed before the control channel opened",
                    ));
                };
                match session_event(parse_signalling(&raw)?) {
                    SessionEvent::RemoteIce(candidate) => {
                        add_remote_ice(peer_connection, candidate).await
                    }
                    SessionEvent::Ended(reason) => {
                        return Err(Error::with_code(
                            ErrorCode::TransportClosed,
                            format!(
                                "the robot ended the session before the control channel opened: {}",
                                reason.as_deref().unwrap_or("no reason given")
                            ),
                        ));
                    }
                    SessionEvent::Refused(details) => return Err(refused(details)),
                    SessionEvent::Ignore => {}
                }
            }
            _ = sleep_until(deadline) => {
                return Err(Error::with_code(
                    ErrorCode::TransportIo,
                    format!("the control channel did not open within {CONTROL_TIMEOUT:?}"),
                ));
            }
        }
    }
}

/// Accept the `control` channel the robot creates, and push its text frames
/// onto a queue `recv` drains.
fn install_data_channel_handler(
    peer_connection: &Arc<RTCPeerConnection>,
    control_tx: mpsc::UnboundedSender<Arc<RTCDataChannel>>,
    incoming: mpsc::UnboundedSender<Option<String>>,
) {
    peer_connection.on_data_channel(Box::new(move |channel: Arc<RTCDataChannel>| {
        let control_tx = control_tx.clone();
        let incoming = incoming.clone();
        Box::pin(async move {
            if channel.label() != CONTROL_LABEL {
                debug!(
                    label = channel.label(),
                    "ignoring a data channel that is not control"
                );
                return;
            }

            let messages = incoming.clone();
            channel.on_message(Box::new(move |message| {
                let messages = messages.clone();
                Box::pin(async move {
                    let line = String::from_utf8_lossy(&message.data).into_owned();
                    let _ = messages.send(Some(line));
                })
            }));

            let closed = incoming.clone();
            channel.on_close(Box::new(move || {
                let closed = closed.clone();
                Box::pin(async move {
                    let _ = closed.send(None);
                })
            }));

            let opened_channel = Arc::clone(&channel);
            channel.on_open(Box::new(move || {
                let control_tx = control_tx.clone();
                let channel = Arc::clone(&opened_channel);
                Box::pin(async move {
                    let _ = control_tx.send(channel);
                })
            }));
        })
    }));
}

/// Trickle our host candidates back to the robot as `peer{ice}` envelopes.
fn install_ice_handler(
    peer_connection: &Arc<RTCPeerConnection>,
    writer: SharedSink,
    session_id: String,
) {
    peer_connection.on_ice_candidate(Box::new(move |candidate: Option<RTCIceCandidate>| {
        let writer = Arc::clone(&writer);
        let session_id = session_id.clone();
        Box::pin(async move {
            let Some(candidate) = candidate else {
                debug!("local ICE gathering complete");
                return;
            };
            let init = match candidate.to_json() {
                Ok(init) => init,
                Err(error) => {
                    warn!(error = %error, "could not serialize a local ICE candidate");
                    return;
                }
            };
            let envelope = json!({
                "type": "peer",
                "sessionId": session_id,
                "ice": {
                    "candidate": init.candidate,
                    "sdpMLineIndex": init.sdp_mline_index,
                },
            });
            if let Err(error) = send_json(&writer, envelope).await {
                warn!(error = %error.coded(), "could not send a local ICE candidate");
            }
        })
    }));
}

/// Keep reading after the session is up: remote candidates arrive over the
/// same socket, and an `endSession` is how the robot says it is done.
fn spawn_signalling_reader(
    mut source: WsSource,
    peer_connection: Arc<RTCPeerConnection>,
    url: String,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        while read_signalling_message(&mut source, peer_connection.as_ref(), &url).await {}
        let _ = peer_connection.close().await;
    })
}

async fn read_signalling_message(
    source: &mut WsSource,
    peer_connection: &RTCPeerConnection,
    url: &str,
) -> bool {
    match read_next_text(source).await {
        Ok(Some(raw)) => handle_signalling_text(raw, peer_connection).await,
        Ok(None) => {
            debug!(url = %url, "signalling socket closed");
            false
        }
        Err(error) => {
            warn!(error = %error.coded(), "signalling read failed");
            false
        }
    }
}

async fn handle_signalling_text(raw: String, peer_connection: &RTCPeerConnection) -> bool {
    match parse_signalling(&raw) {
        Ok(message) => handle_session_event(session_event(message), peer_connection).await,
        Err(error) => {
            warn!(error = %error.coded(), "ignoring a malformed signalling message");
            true
        }
    }
}

async fn handle_session_event(event: SessionEvent, peer_connection: &RTCPeerConnection) -> bool {
    match event {
        SessionEvent::RemoteIce(candidate) => {
            add_remote_ice(peer_connection, candidate).await;
            true
        }
        SessionEvent::Ended(reason) => {
            info!(
                reason = reason.as_deref().unwrap_or("no reason given"),
                "the robot ended the WebRTC session"
            );
            false
        }
        SessionEvent::Refused(details) => {
            warn!(
                details = %details,
                "the signalling server refused the session; closing it"
            );
            false
        }
        SessionEvent::Ignore => true,
    }
}

async fn add_remote_ice(peer_connection: &RTCPeerConnection, candidate: IceCandidate) {
    let init = RTCIceCandidateInit {
        candidate: candidate.candidate,
        sdp_mid: candidate.sdp_mid,
        sdp_mline_index: candidate.sdp_mline_index,
        username_fragment: None,
    };
    if let Err(error) = peer_connection.add_ice_candidate(init).await {
        warn!(error = %error, "could not add a remote ICE candidate");
    }
}

async fn send_json(writer: &SharedSink, value: Value) -> Result<()> {
    let mut sink = writer.lock().await;
    sink.send(Message::text(value.to_string()))
        .await
        .map_err(|error| {
            Error::with_code(
                ErrorCode::TransportIo,
                format!("signalling send failed: {error}"),
            )
        })
}

/// One text frame from the signalling socket, skipping the control frames a
/// WebSocket carries in band. `Ok(None)` is a clean close.
async fn read_next_text(source: &mut WsSource) -> Result<Option<String>> {
    while let Some(frame) = source.next().await {
        match frame {
            Ok(Message::Text(text)) => return Ok(Some(text.to_string())),
            Ok(Message::Close(frame)) => {
                debug!(?frame, "signalling socket closed by the robot");
                return Ok(None);
            }
            Ok(Message::Binary(bytes)) => {
                debug!(bytes = bytes.len(), "ignoring a binary signalling message");
            }
            Ok(_) => {}
            Err(error) => {
                return Err(Error::with_code(
                    ErrorCode::TransportIo,
                    format!("signalling read failed: {error}"),
                ));
            }
        }
    }
    Ok(None)
}

// ── the signalling protocol, as a pure state machine ────────────────────────
//
// Kept free of sockets and of `webrtc` types so the message shapes and the
// handshake order can be tested without a robot. The wire is
// `gst-plugins-rs`' `net/webrtc/protocol`; `remote-webrtc.md` §7 lists it and
// `mediad/webclient/index.html` is the hand-written reference.

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Producer {
    id: String,
    api_version: Option<u32>,
    rotate: Option<u16>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct IceCandidate {
    candidate: String,
    sdp_mline_index: Option<u16>,
    sdp_mid: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum SignallingMessage {
    Welcome {
        peer_id: Option<String>,
    },
    List {
        producers: Vec<Producer>,
    },
    SessionStarted {
        peer_id: Option<String>,
        session_id: String,
    },
    /// The producer's SDP. This transport only answers, so an answer here is an
    /// error rather than a message to handle.
    Offer {
        sdp: String,
    },
    Ice {
        candidate: IceCandidate,
    },
    EndSession {
        reason: Option<String>,
    },
    Error {
        details: String,
    },
    Unknown {
        kind: String,
    },
}

fn parse_signalling(raw: &str) -> Result<SignallingMessage> {
    let value: Value = serde_json::from_str(raw).map_err(|error| {
        Error::with_code(
            ErrorCode::ProtocolMalformed,
            format!("a signalling message is not JSON: {error}"),
        )
    })?;
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| malformed("a signalling message has no string `type`"))?;
    parse_message(kind, &value)
}

fn parse_message(kind: &str, value: &Value) -> Result<SignallingMessage> {
    Ok(match kind {
        "welcome" => SignallingMessage::Welcome {
            peer_id: string_field(value, "peerId"),
        },
        "list" => SignallingMessage::List {
            producers: parse_producers(value),
        },
        "sessionStarted" => return parse_session_started(value),
        "peer" => return parse_peer(value),
        "endSession" => SignallingMessage::EndSession {
            reason: string_field(value, "reason"),
        },
        "error" => SignallingMessage::Error {
            details: string_field(value, "details")
                .unwrap_or_else(|| "the signalling server reported an error".to_owned()),
        },
        other => SignallingMessage::Unknown {
            kind: other.to_owned(),
        },
    })
}

fn parse_session_started(value: &Value) -> Result<SignallingMessage> {
    Ok(SignallingMessage::SessionStarted {
        peer_id: string_field(value, "peerId"),
        session_id: string_field(value, "sessionId")
            .ok_or_else(|| malformed("`sessionStarted` has no string `sessionId`"))?,
    })
}

fn parse_producers(value: &Value) -> Vec<Producer> {
    value
        .get("producers")
        .and_then(Value::as_array)
        .map(|producers| {
            producers
                .iter()
                .filter_map(|producer| {
                    // A producer without an id cannot be started, so it is not
                    // offered; the other fields are optional.
                    let id = producer.get("id").and_then(Value::as_str)?.to_owned();
                    let meta = producer.get("meta");
                    Some(Producer {
                        id,
                        // `mediad` writes meta fields into a `GstStructure`, so
                        // `api_version` arrives as a string; the rendezvous
                        // path sends a number. Accept both.
                        api_version: meta
                            .and_then(|meta| number_or_string(meta.get("api_version")))
                            .and_then(|value| u32::try_from(value).ok()),
                        rotate: meta
                            .and_then(|meta| number_or_string(meta.get("rotate")))
                            .and_then(|value| u16::try_from(value).ok()),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_peer(value: &Value) -> Result<SignallingMessage> {
    if let Some(sdp) = value.get("sdp") {
        let kind = sdp.get("type").and_then(Value::as_str).unwrap_or_default();
        let description = sdp.get("sdp").and_then(Value::as_str).ok_or_else(|| {
            malformed("a `peer` message has an `sdp` object without an SDP string")
        })?;
        if kind != "offer" {
            return Err(malformed(format!(
                "expected an SDP offer from the robot, got `{kind}`"
            )));
        }
        return Ok(SignallingMessage::Offer {
            sdp: description.to_owned(),
        });
    }

    if let Some(ice) = value.get("ice") {
        let candidate = ice
            .get("candidate")
            .and_then(Value::as_str)
            .ok_or_else(|| malformed("a `peer` ICE message has no string `candidate`"))?;
        return Ok(SignallingMessage::Ice {
            candidate: IceCandidate {
                candidate: candidate.to_owned(),
                sdp_mline_index: ice
                    .get("sdpMLineIndex")
                    .and_then(Value::as_u64)
                    .and_then(|index| u16::try_from(index).ok()),
                sdp_mid: string_field(ice, "sdpMid"),
            },
        });
    }

    Err(malformed(
        "a `peer` message carries neither `sdp` nor `ice`",
    ))
}

fn string_field(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(Value::as_str).map(str::to_owned)
}

fn number_or_string(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

/// What a signalling message means once a session exists.
///
/// Shared by the wait for `control` and the reader that outlives it, so a
/// refusal cannot be ignored by one path while the other handles it.
#[derive(Clone, Debug, Eq, PartialEq)]
enum SessionEvent {
    RemoteIce(IceCandidate),
    Ended(Option<String>),
    Refused(String),
    Ignore,
}

fn session_event(message: SignallingMessage) -> SessionEvent {
    match message {
        SignallingMessage::Ice { candidate } => SessionEvent::RemoteIce(candidate),
        SignallingMessage::EndSession { reason } => SessionEvent::Ended(reason),
        SignallingMessage::Error { details } => SessionEvent::Refused(details),
        _ => SessionEvent::Ignore,
    }
}

fn refused(details: String) -> Error {
    Error::with_code(
        ErrorCode::RpcRejected,
        format!("the robot's signalling server refused the session: {details}"),
    )
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Phase {
    #[default]
    Welcome,
    Listing,
    Negotiating,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Step {
    None,
    SendList,
    StartSession { peer_id: String },
    RemoteIce { candidate: IceCandidate },
    Negotiate { session_id: String, offer: String },
    Ended { reason: Option<String> },
}

/// The signalling handshake without the socket: what to send next, given what
/// the robot just said.
#[derive(Debug, Default)]
struct Handshake {
    phase: Phase,
    consumer_peer_id: Option<String>,
    producer: Option<Producer>,
    session_id: Option<String>,
    offer: Option<String>,
}

impl Handshake {
    fn on_message(&mut self, message: SignallingMessage) -> Result<Step> {
        match message {
            SignallingMessage::Welcome { peer_id } => Ok(self.on_welcome(peer_id)),
            SignallingMessage::List { producers } => self.on_list(producers),
            SignallingMessage::SessionStarted {
                peer_id,
                session_id,
            } => self.on_session_started(peer_id, session_id),
            SignallingMessage::Offer { sdp } => {
                self.offer = Some(sdp);
                self.advance()
            }
            SignallingMessage::Ice { candidate } => Ok(Step::RemoteIce { candidate }),
            SignallingMessage::EndSession { reason } => Ok(Step::Ended { reason }),
            SignallingMessage::Error { details } => Err(refused(details)),
            SignallingMessage::Unknown { kind } => {
                debug!(kind, "ignoring an unknown signalling message");
                Ok(Step::None)
            }
        }
    }

    fn on_welcome(&mut self, peer_id: Option<String>) -> Step {
        if self.phase != Phase::Welcome {
            debug!("ignoring a second welcome");
            return Step::None;
        }
        self.consumer_peer_id = peer_id;
        self.phase = Phase::Listing;
        Step::SendList
    }

    fn on_list(&mut self, producers: Vec<Producer>) -> Result<Step> {
        if self.phase != Phase::Listing {
            debug!(
                count = producers.len(),
                "ignoring a list outside the handshake"
            );
            return Ok(Step::None);
        }
        let Some(producer) = producers.into_iter().next() else {
            return Err(Error::with_code(
                ErrorCode::TransportIo,
                "the robot lists no producer; its pipeline has not reached PLAYING",
            ));
        };
        let peer_id = producer.id.clone();
        self.producer = Some(producer);
        self.phase = Phase::Negotiating;
        Ok(Step::StartSession { peer_id })
    }

    fn on_session_started(&mut self, peer_id: Option<String>, session_id: String) -> Result<Step> {
        debug!(
            peer_id = peer_id.as_deref().unwrap_or("unknown"),
            "the robot started a session"
        );
        self.session_id = Some(session_id);
        self.advance()
    }

    fn info(&self) -> SessionInfo {
        SessionInfo {
            peer_id: self.consumer_peer_id.clone(),
            api_version: self
                .producer
                .as_ref()
                .and_then(|producer| producer.api_version),
            rotate: self.producer.as_ref().and_then(|producer| producer.rotate),
        }
    }

    /// The offer and the session id may arrive in either order. Negotiation
    /// starts once both are here, and never before the producer is chosen.
    fn advance(&mut self) -> Result<Step> {
        if self.phase != Phase::Negotiating {
            return Err(malformed(
                "the robot began negotiating before its welcome and producer list",
            ));
        }
        match (self.session_id.clone(), self.offer.clone()) {
            (Some(session_id), Some(offer)) => Ok(Step::Negotiate { session_id, offer }),
            _ => Ok(Step::None),
        }
    }
}

fn malformed(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::ProtocolMalformed, message)
}

fn webrtc_error(step: &str, error: impl std::fmt::Display) -> Error {
    Error::with_code(
        ErrorCode::TransportIo,
        format!("webrtc {step} failed: {error}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_gets_the_signalling_port() {
        let transport = WebRtcTransport::new("duck.local");
        assert_eq!(transport.signalling_url(), "ws://duck.local:8443");
    }

    #[test]
    fn a_full_url_is_used_unchanged() {
        let transport = WebRtcTransport::new("ws://10.0.0.7:9443");
        assert_eq!(transport.signalling_url(), "ws://10.0.0.7:9443");
    }

    #[test]
    fn welcome_captures_the_assigned_peer_id() {
        let message = parse_signalling(r#"{"type":"welcome","peerId":"consumer-1"}"#).unwrap();
        assert_eq!(
            message,
            SignallingMessage::Welcome {
                peer_id: Some("consumer-1".to_owned())
            }
        );
    }

    #[test]
    fn list_reads_meta_as_a_number_and_as_a_string() {
        let raw = r#"{
            "type": "list",
            "producers": [
                {"id": "producer-1", "meta": {"api_version": "13", "rotate": 90, "name": "duck"}},
                {"id": "producer-2", "meta": {"release": "0.12.0"}},
                {"meta": {"api_version": 1}}
            ]
        }"#;
        let message = parse_signalling(raw).unwrap();
        assert_eq!(
            message,
            SignallingMessage::List {
                producers: vec![
                    Producer {
                        id: "producer-1".to_owned(),
                        api_version: Some(13),
                        rotate: Some(90),
                    },
                    Producer {
                        id: "producer-2".to_owned(),
                        api_version: None,
                        rotate: None,
                    },
                ]
            }
        );
    }

    #[test]
    fn session_started_carries_both_ids() {
        let message = parse_signalling(
            r#"{"type":"sessionStarted","peerId":"producer-1","sessionId":"s-1"}"#,
        )
        .unwrap();
        assert_eq!(
            message,
            SignallingMessage::SessionStarted {
                peer_id: Some("producer-1".to_owned()),
                session_id: "s-1".to_owned(),
            }
        );
    }

    #[test]
    fn a_peer_sdp_offer_is_an_offer() {
        let message = parse_signalling(
            r#"{"type":"peer","sessionId":"s-1","sdp":{"type":"offer","sdp":"v=0\r\n"}}"#,
        )
        .unwrap();
        assert_eq!(
            message,
            SignallingMessage::Offer {
                sdp: "v=0\r\n".to_owned()
            }
        );
    }

    #[test]
    fn a_peer_answer_is_rejected() {
        let error = parse_signalling(
            r#"{"type":"peer","sessionId":"s-1","sdp":{"type":"answer","sdp":"v=0\r\n"}}"#,
        )
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::ProtocolMalformed);
    }

    #[test]
    fn a_peer_ice_candidate_is_read() {
        let message = parse_signalling(
            r#"{"type":"peer","sessionId":"s-1","ice":{"candidate":"candidate:1 1 udp 1 10.0.0.2 5000 typ host","sdpMLineIndex":0,"sdpMid":"0"}}"#,
        )
        .unwrap();
        assert_eq!(
            message,
            SignallingMessage::Ice {
                candidate: IceCandidate {
                    candidate: "candidate:1 1 udp 1 10.0.0.2 5000 typ host".to_owned(),
                    sdp_mline_index: Some(0),
                    sdp_mid: Some("0".to_owned()),
                }
            }
        );
    }

    #[test]
    fn a_peer_without_sdp_or_ice_is_malformed() {
        let error = parse_signalling(r#"{"type":"peer","sessionId":"s-1"}"#).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ProtocolMalformed);
    }

    #[test]
    fn a_message_without_a_type_is_malformed() {
        let error = parse_signalling(r#"{"peerId":"x"}"#).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ProtocolMalformed);
    }

    #[test]
    fn an_unknown_type_is_not_an_error() {
        let message = parse_signalling(r#"{"type":"peerStatusChanged"}"#).unwrap();
        assert_eq!(
            message,
            SignallingMessage::Unknown {
                kind: "peerStatusChanged".to_owned()
            }
        );
    }

    #[test]
    fn the_handshake_walks_welcome_list_session_offer() {
        let mut handshake = Handshake::default();

        assert_eq!(
            handshake
                .on_message(SignallingMessage::Welcome {
                    peer_id: Some("consumer-1".to_owned())
                })
                .unwrap(),
            Step::SendList
        );
        assert_eq!(
            handshake
                .on_message(SignallingMessage::List {
                    producers: vec![Producer {
                        id: "producer-1".to_owned(),
                        api_version: Some(13),
                        rotate: Some(90),
                    }]
                })
                .unwrap(),
            Step::StartSession {
                peer_id: "producer-1".to_owned()
            }
        );
        assert_eq!(
            handshake
                .on_message(SignallingMessage::SessionStarted {
                    peer_id: Some("producer-1".to_owned()),
                    session_id: "s-1".to_owned(),
                })
                .unwrap(),
            Step::None
        );
        assert_eq!(
            handshake
                .on_message(SignallingMessage::Offer {
                    sdp: "v=0\r\n".to_owned()
                })
                .unwrap(),
            Step::Negotiate {
                session_id: "s-1".to_owned(),
                offer: "v=0\r\n".to_owned(),
            }
        );
        assert_eq!(
            handshake
                .producer
                .as_ref()
                .map(|producer| producer.api_version),
            Some(Some(13))
        );
        assert_eq!(handshake.consumer_peer_id.as_deref(), Some("consumer-1"));
    }

    #[test]
    fn a_second_welcome_and_a_late_list_are_ignored() {
        let mut handshake = Handshake::default();
        assert_eq!(
            handshake
                .on_message(SignallingMessage::Welcome {
                    peer_id: Some("consumer-1".to_owned())
                })
                .unwrap(),
            Step::SendList
        );
        assert_eq!(
            handshake
                .on_message(SignallingMessage::Welcome {
                    peer_id: Some("consumer-2".to_owned())
                })
                .unwrap(),
            Step::None
        );
        handshake
            .on_message(SignallingMessage::List {
                producers: vec![Producer {
                    id: "producer-1".to_owned(),
                    ..Producer::default()
                }],
            })
            .unwrap();
        assert_eq!(
            handshake
                .on_message(SignallingMessage::List { producers: vec![] })
                .unwrap(),
            Step::None
        );
        assert_eq!(handshake.consumer_peer_id.as_deref(), Some("consumer-1"));
    }

    #[test]
    fn ice_end_and_unknown_messages_keep_their_meaning() {
        let mut handshake = Handshake::default();
        let candidate = IceCandidate {
            candidate: "candidate:1".to_owned(),
            sdp_mline_index: Some(0),
            sdp_mid: Some("0".to_owned()),
        };
        assert_eq!(
            handshake
                .on_message(SignallingMessage::Ice {
                    candidate: candidate.clone()
                })
                .unwrap(),
            Step::RemoteIce { candidate }
        );
        assert_eq!(
            handshake
                .on_message(SignallingMessage::EndSession {
                    reason: Some("done".to_owned())
                })
                .unwrap(),
            Step::Ended {
                reason: Some("done".to_owned())
            }
        );
        assert_eq!(
            handshake
                .on_message(SignallingMessage::Unknown {
                    kind: "peerStatusChanged".to_owned()
                })
                .unwrap(),
            Step::None
        );
    }

    #[test]
    fn an_offer_before_session_started_waits_for_the_id() {
        let mut handshake = Handshake::default();
        handshake
            .on_message(SignallingMessage::Welcome { peer_id: None })
            .unwrap();
        handshake
            .on_message(SignallingMessage::List {
                producers: vec![Producer {
                    id: "producer-1".to_owned(),
                    ..Producer::default()
                }],
            })
            .unwrap();

        assert_eq!(
            handshake
                .on_message(SignallingMessage::Offer {
                    sdp: "v=0\r\n".to_owned()
                })
                .unwrap(),
            Step::None
        );
        assert_eq!(
            handshake
                .on_message(SignallingMessage::SessionStarted {
                    peer_id: None,
                    session_id: "s-1".to_owned(),
                })
                .unwrap(),
            Step::Negotiate {
                session_id: "s-1".to_owned(),
                offer: "v=0\r\n".to_owned(),
            }
        );
    }

    #[test]
    fn a_list_with_no_producer_is_a_transport_failure() {
        let mut handshake = Handshake::default();
        handshake
            .on_message(SignallingMessage::Welcome { peer_id: None })
            .unwrap();
        let error = handshake
            .on_message(SignallingMessage::List { producers: vec![] })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::TransportIo);
    }

    #[test]
    fn negotiating_before_the_producer_list_is_malformed() {
        let mut handshake = Handshake::default();
        let error = handshake
            .on_message(SignallingMessage::Offer {
                sdp: "v=0\r\n".to_owned(),
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::ProtocolMalformed);
    }

    #[test]
    fn a_signalling_error_is_a_rejection() {
        let mut handshake = Handshake::default();
        let error = handshake
            .on_message(SignallingMessage::Error {
                details: "no such peer".to_owned(),
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::RpcRejected);
    }

    #[test]
    fn a_signalling_error_after_negotiation_is_a_refusal() {
        let event = session_event(SignallingMessage::Error {
            details: "no such peer".to_owned(),
        });
        assert_eq!(event, SessionEvent::Refused("no such peer".to_owned()));
        assert_eq!(
            refused("no such peer".to_owned()).code(),
            ErrorCode::RpcRejected
        );
    }

    #[test]
    fn session_events_keep_ice_and_end_session_and_ignore_the_rest() {
        let candidate = IceCandidate {
            candidate: "candidate:1".to_owned(),
            sdp_mline_index: Some(0),
            sdp_mid: Some("0".to_owned()),
        };
        assert_eq!(
            session_event(SignallingMessage::Ice {
                candidate: candidate.clone()
            }),
            SessionEvent::RemoteIce(candidate)
        );
        assert_eq!(
            session_event(SignallingMessage::EndSession {
                reason: Some("replaced".to_owned())
            }),
            SessionEvent::Ended(Some("replaced".to_owned()))
        );
        assert_eq!(
            session_event(SignallingMessage::Unknown {
                kind: "peerStatusChanged".to_owned()
            }),
            SessionEvent::Ignore
        );
        assert_eq!(
            session_event(SignallingMessage::Offer {
                sdp: "v=0\r\n".to_owned()
            }),
            SessionEvent::Ignore
        );
    }

    #[test]
    fn end_session_carries_its_reason() {
        let message = parse_signalling(r#"{"type":"endSession","reason":"replaced"}"#).unwrap();
        assert_eq!(
            message,
            SignallingMessage::EndSession {
                reason: Some("replaced".to_owned())
            }
        );
    }
}
