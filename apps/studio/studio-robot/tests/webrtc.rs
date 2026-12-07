//! Evidence for the WebRTC spike that does not need a robot, plus the hardware
//! test that does.
//!
//! The signalling state machine and message parsing are unit-tested beside the
//! implementation in `src/transport/webrtc.rs`. What is here is the part a
//! unit test cannot pin: whether the `webrtc` crate completes DTLS and SCTP at
//! all, and whether this transport can reach a real robot's API.

#![cfg(feature = "webrtc")]

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use studio_robot::ControlTransport;
use studio_robot::transport::WebRtcTransport;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{WebSocketStream, accept_async};
use webrtc::api::APIBuilder;
use webrtc::api::media_engine::MediaEngine;
use webrtc::data_channel::RTCDataChannel;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

const TIMEOUT: Duration = Duration::from_secs(10);

// `cargo test --workspace` can enable both rustls providers in one binary;
// auto-selection then panics, so the tests pick one the same way `open` does.
fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Two `webrtc` peers in one process, exchanging a reliable data channel.
///
/// This proves the crate's ICE, DTLS and SCTP stacks complete a connection on
/// this machine. It does **not** prove interoperability with GStreamer's
/// `webrtcsink`; only `control_channel_reaches_the_robot_api` below can, and
/// that needs a robot.
#[tokio::test]
async fn webrtc_crate_completes_dtls_and_sctp() {
    let offerer = peer_connection().await;
    let answerer = peer_connection().await;

    // The robot creates the channel before it offers, so the offerer here does
    // the same and the answerer sees it through `on_data_channel`.
    let control = offerer
        .create_data_channel("control", None)
        .await
        .expect("create the control channel");
    let (offerer_open_tx, offerer_open_rx) = oneshot::channel();
    control.on_open(Box::new(move || {
        Box::pin(async move {
            let _ = offerer_open_tx.send(());
        })
    }));

    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel::<String>();
    let (answer_open_tx, answer_open_rx) = oneshot::channel::<Arc<RTCDataChannel>>();
    let mut answer_open_tx = Some(answer_open_tx);
    answerer.on_data_channel(Box::new(move |channel: Arc<RTCDataChannel>| {
        let answer = answer_tx.clone();
        let opened = answer_open_tx.take();
        Box::pin(async move {
            channel.on_message(Box::new(move |message| {
                let answer = answer.clone();
                Box::pin(async move {
                    let _ = answer.send(String::from_utf8_lossy(&message.data).into_owned());
                })
            }));
            if let Some(opened) = opened {
                let _ = opened.send(channel);
            }
        })
    }));

    let offer = offerer.create_offer(None).await.expect("create an offer");
    offerer
        .set_local_description(offer)
        .await
        .expect("set the offer as local");
    let mut gathering = offerer.gathering_complete_promise().await;
    let _ = tokio::time::timeout(TIMEOUT, gathering.recv())
        .await
        .expect("ICE gathering to finish");
    let offer = offerer
        .local_description()
        .await
        .expect("a local offer after gathering");

    answerer
        .set_remote_description(offer)
        .await
        .expect("accept the offer");
    let answer = answerer
        .create_answer(None)
        .await
        .expect("create an answer");
    answerer
        .set_local_description(answer)
        .await
        .expect("set the answer as local");
    let mut gathering = answerer.gathering_complete_promise().await;
    let _ = tokio::time::timeout(TIMEOUT, gathering.recv())
        .await
        .expect("ICE gathering to finish");
    let answer = answerer
        .local_description()
        .await
        .expect("a local answer after gathering");

    offerer
        .set_remote_description(answer)
        .await
        .expect("accept the answer");

    tokio::time::timeout(TIMEOUT, offerer_open_rx)
        .await
        .expect("the offerer's channel to open")
        .expect("the open handler to run");
    tokio::time::timeout(TIMEOUT, answer_open_rx)
        .await
        .expect("the answerer to accept the channel")
        .expect("the data channel handler to run");

    control.send_text("spike").await.expect("send a text frame");
    let received = tokio::time::timeout(TIMEOUT, answer_rx.recv())
        .await
        .expect("a message across the channel")
        .expect("the message handler to run");
    assert_eq!(received, "spike");

    let _ = offerer.close().await;
    let _ = answerer.close().await;
}

async fn peer_connection() -> Arc<RTCPeerConnection> {
    install_crypto_provider();
    // No media is registered: this test is data-only, so the offer carries
    // just the application m-line and needs no codec match.
    let api = APIBuilder::new()
        .with_media_engine(MediaEngine::default())
        .build();
    Arc::new(
        api.new_peer_connection(RTCConfiguration::default())
            .await
            .expect("create a peer connection"),
    )
}

async fn next_text(socket: &mut WebSocketStream<TcpStream>) -> Value {
    loop {
        let frame = socket
            .next()
            .await
            .expect("a signalling frame")
            .expect("a valid signalling frame");
        if let Message::Text(text) = frame {
            return serde_json::from_str(text.as_str()).expect("JSON signalling");
        }
    }
}

async fn next_answer(socket: &mut WebSocketStream<TcpStream>) -> Value {
    loop {
        let message = next_text(socket).await;
        if message["type"] == "peer" && message.get("sdp").is_some() {
            return message;
        }
    }
}

async fn send_json(socket: &mut WebSocketStream<TcpStream>, value: Value) {
    socket
        .send(Message::text(value.to_string()))
        .await
        .expect("send a signalling frame");
}

/// A local signalling server plus a real `webrtc` peer. This is the smallest
/// honest check of [`WebRtcTransport::open`] that does not need a robot: it
/// walks welcome, list, startSession, offer/answer, the control channel, and an
/// `endSession` on the way out.
#[tokio::test]
async fn a_fake_signalling_server_completes_the_handshake() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream)
            .await
            .expect("accept a signalling client");

        send_json(&mut socket, json!({"type": "peerStatusChanged"})).await;
        socket
            .send(Message::binary(b"ignored".to_vec()))
            .await
            .unwrap();
        socket.send(Message::Ping(Vec::new().into())).await.unwrap();
        send_json(
            &mut socket,
            json!({"type": "welcome", "peerId": "consumer-1"}),
        )
        .await;

        let list = tokio::time::timeout(TIMEOUT, next_text(&mut socket))
            .await
            .expect("the client lists producers");
        assert_eq!(list["type"], "list");
        send_json(
            &mut socket,
            json!({
                "type": "list",
                "producers": [{
                    "id": "producer-1",
                    "meta": {"api_version": "28", "rotate": "0"}
                }]
            }),
        )
        .await;

        let start = tokio::time::timeout(TIMEOUT, next_text(&mut socket))
            .await
            .expect("the client starts the session");
        assert_eq!(start["type"], "startSession");
        assert_eq!(start["peerId"], "producer-1");

        send_json(
            &mut socket,
            json!({
                "type": "peer",
                "ice": {
                    "candidate": "candidate:1 1 UDP 1 127.0.0.1 9 typ host",
                    "sdpMLineIndex": 0,
                    "sdpMid": "0"
                }
            }),
        )
        .await;

        let robot = peer_connection().await;
        let control = robot
            .create_data_channel("control", None)
            .await
            .expect("create the robot's control channel");
        let (open_tx, open_rx) = oneshot::channel();
        control.on_open(Box::new(move || {
            Box::pin(async move {
                let _ = open_tx.send(());
            })
        }));
        let (message_tx, mut message_rx) = mpsc::unbounded_channel::<String>();
        control.on_message(Box::new(move |message| {
            let message_tx = message_tx.clone();
            Box::pin(async move {
                let _ = message_tx.send(String::from_utf8_lossy(&message.data).into_owned());
            })
        }));

        let offer = robot.create_offer(None).await.expect("create an offer");
        robot
            .set_local_description(offer)
            .await
            .expect("set the offer as local");
        let mut gathering = robot.gathering_complete_promise().await;
        let _ = tokio::time::timeout(TIMEOUT, gathering.recv())
            .await
            .expect("ICE gathering to finish");
        let offer = robot
            .local_description()
            .await
            .expect("a local offer after gathering");

        send_json(
            &mut socket,
            json!({
                "type": "sessionStarted",
                "peerId": "producer-1",
                "sessionId": "s-1"
            }),
        )
        .await;
        send_json(
            &mut socket,
            json!({
                "type": "peer",
                "sessionId": "s-1",
                "sdp": {"type": "offer", "sdp": offer.sdp}
            }),
        )
        .await;

        let answer = tokio::time::timeout(TIMEOUT, next_answer(&mut socket))
            .await
            .expect("the client answers the offer");
        let answer = RTCSessionDescription::answer(
            answer["sdp"]["sdp"]
                .as_str()
                .expect("an SDP answer")
                .to_owned(),
        )
        .expect("parse the answer");
        robot
            .set_remote_description(answer)
            .await
            .expect("accept the answer");

        tokio::time::timeout(TIMEOUT, open_rx)
            .await
            .expect("the robot's control channel to open")
            .expect("the open handler to run");

        let hello = tokio::time::timeout(TIMEOUT, message_rx.recv())
            .await
            .expect("the client's first message")
            .expect("the message handler to run");
        assert_eq!(hello, "hello");
        control.send_text("world").await.expect("send a reply");

        let done = tokio::time::timeout(TIMEOUT, message_rx.recv())
            .await
            .expect("the client's acknowledgement")
            .expect("the message handler to run");
        assert_eq!(done, "done");

        send_json(&mut socket, json!({"type": "peerStatusChanged"})).await;
        send_json(&mut socket, json!({"type": "endSession", "reason": "done"})).await;
        while socket.next().await.is_some() {}
        let _ = robot.close().await;
    });

    let mut transport = WebRtcTransport::new(format!("ws://{address}"));
    let session = tokio::time::timeout(TIMEOUT, transport.open())
        .await
        .expect("the handshake completes within ten seconds")
        .expect("complete the handshake");
    assert_eq!(session.peer_id.as_deref(), Some("consumer-1"));
    assert_eq!(session.api_version, Some(28));
    assert_eq!(session.rotate, Some(0));

    transport.send("hello").await.expect("send a control line");
    let world = tokio::time::timeout(TIMEOUT, transport.recv())
        .await
        .expect("the robot's reply")
        .expect("read the control line")
        .expect("a reply");
    assert_eq!(world, "world");
    transport.send("done").await.expect("acknowledge the reply");
    let closed = tokio::time::timeout(TIMEOUT, transport.recv())
        .await
        .expect("the session to end")
        .expect("read the close");
    assert_eq!(closed, None);

    transport.close().await.expect("close the transport");
    server.await.expect("the signalling server");
}

/// An `endSession` before negotiation is a closed transport, not a timeout.
#[tokio::test]
async fn signalling_end_before_negotiation_is_a_closed_transport() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream)
            .await
            .expect("accept a signalling client");
        send_json(
            &mut socket,
            json!({"type": "welcome", "peerId": "consumer-1"}),
        )
        .await;
        let list = tokio::time::timeout(TIMEOUT, next_text(&mut socket))
            .await
            .expect("the client lists producers");
        assert_eq!(list["type"], "list");
        send_json(
            &mut socket,
            json!({"type": "endSession", "reason": "maintenance"}),
        )
        .await;
        let _ = socket.close(None).await;
    });

    let mut transport = WebRtcTransport::new(format!("ws://{address}"));
    let error = transport.open().await.expect_err("the handshake must fail");
    assert_eq!(error.code(), studio_core::ErrorCode::TransportClosed);
    assert!(error.to_string().contains("maintenance"));
    server.await.expect("the signalling server");
}

#[tokio::test]
async fn a_refused_signalling_connection_is_a_transport_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);

    let mut transport = WebRtcTransport::new(format!("ws://{address}"));
    let error = transport.open().await.expect_err("connect must fail");
    assert_eq!(error.code(), studio_core::ErrorCode::TransportIo);
}

#[tokio::test]
async fn signalling_end_while_waiting_for_control_fails_the_open() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream)
            .await
            .expect("accept a signalling client");
        send_json(
            &mut socket,
            json!({"type": "welcome", "peerId": "consumer-1"}),
        )
        .await;
        let list = tokio::time::timeout(TIMEOUT, next_text(&mut socket))
            .await
            .expect("the client lists producers");
        assert_eq!(list["type"], "list");
        send_json(
            &mut socket,
            json!({
                "type": "list",
                "producers": [{"id": "producer-1", "meta": {"api_version": 28}}]
            }),
        )
        .await;
        let start = tokio::time::timeout(TIMEOUT, next_text(&mut socket))
            .await
            .expect("the client starts the session");
        assert_eq!(start["type"], "startSession");

        let robot = peer_connection().await;
        let _video = robot
            .create_data_channel("video", None)
            .await
            .expect("create a channel that is not control");
        let offer = robot.create_offer(None).await.expect("create an offer");
        robot
            .set_local_description(offer)
            .await
            .expect("set the offer as local");
        let mut gathering = robot.gathering_complete_promise().await;
        let _ = tokio::time::timeout(TIMEOUT, gathering.recv())
            .await
            .expect("ICE gathering to finish");
        let offer = robot
            .local_description()
            .await
            .expect("a local offer after gathering");

        send_json(
            &mut socket,
            json!({
                "type": "sessionStarted",
                "peerId": "producer-1",
                "sessionId": "s-1"
            }),
        )
        .await;
        send_json(
            &mut socket,
            json!({
                "type": "peer",
                "sessionId": "s-1",
                "sdp": {"type": "offer", "sdp": offer.sdp}
            }),
        )
        .await;

        let answer = tokio::time::timeout(TIMEOUT, next_answer(&mut socket))
            .await
            .expect("the client answers the offer");
        let answer = RTCSessionDescription::answer(
            answer["sdp"]["sdp"]
                .as_str()
                .expect("an SDP answer")
                .to_owned(),
        )
        .expect("parse the answer");
        robot
            .set_remote_description(answer)
            .await
            .expect("accept the answer");

        send_json(
            &mut socket,
            json!({"type": "endSession", "reason": "no control channel"}),
        )
        .await;
        let _ = socket.close(None).await;
        let _ = robot.close().await;
    });

    let mut transport = WebRtcTransport::new(format!("ws://{address}"));
    let error = transport
        .open()
        .await
        .expect_err("the open must fail without a control channel");
    assert_eq!(error.code(), studio_core::ErrorCode::TransportClosed);
    assert!(
        error
            .to_string()
            .contains("before the control channel opened")
    );
    server.await.expect("the signalling server");
}

#[tokio::test]
async fn a_signalling_socket_that_drops_is_a_transport_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(stream)
            .await
            .expect("accept a signalling client");
        send_json(
            &mut socket,
            json!({"type": "welcome", "peerId": "consumer-1"}),
        )
        .await;
        let _ = socket.get_mut().shutdown().await;
    });

    let mut transport = WebRtcTransport::new(format!("ws://{address}"));
    let error = transport
        .open()
        .await
        .expect_err("the dropped socket must fail");
    assert_eq!(error.code(), studio_core::ErrorCode::TransportIo);
    server.await.expect("the signalling server");
}

/// Open a real session, ask for `system.info`, and read the reply.
///
/// Run it against a robot on the LAN:
///
/// ```text
/// STUDIO_ROBOT=duck.local cargo test -p studio-robot --features webrtc \
///     --test webrtc -- --ignored --nocapture
/// ```
///
/// It is ignored rather than absent because the `webrtc` crate has never been
/// proven against `webrtcsink`; this is how that proof is produced.
#[tokio::test]
#[ignore = "needs a robot on the LAN; set STUDIO_ROBOT and pass --ignored"]
async fn control_channel_reaches_the_robot_api() {
    let robot =
        std::env::var("STUDIO_ROBOT").expect("set STUDIO_ROBOT to the robot's host or ws:// URL");

    let mut transport = WebRtcTransport::new(robot);
    let session = transport
        .open()
        .await
        .expect("open a WebRTC control channel");

    assert!(
        session.peer_id.is_some(),
        "the signalling server assigns an id in welcome"
    );

    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "system.info", "params": {}});
    transport
        .send(&request.to_string())
        .await
        .expect("send system.info");

    let reply = tokio::time::timeout(TIMEOUT, async {
        loop {
            match transport.recv().await.expect("read a control line") {
                Some(line) => {
                    let value: Value = serde_json::from_str(&line)
                        .expect("the control channel carries JSON-RPC objects");
                    if value.get("id") == Some(&json!(1)) {
                        return value;
                    }
                }
                None => panic!("the control channel closed before the reply"),
            }
        }
    })
    .await
    .expect("a reply within ten seconds");

    assert!(
        reply.get("result").is_some() || reply.get("error").is_some(),
        "a JSON-RPC reply has a result or an error: {reply}"
    );

    transport.close().await.expect("close the transport");
}
