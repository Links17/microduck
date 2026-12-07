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

use serde_json::{Value, json};
use studio_robot::ControlTransport;
use studio_robot::transport::WebRtcTransport;
use tokio::sync::{mpsc, oneshot};
use webrtc::api::APIBuilder;
use webrtc::api::media_engine::MediaEngine;
use webrtc::data_channel::RTCDataChannel;
use webrtc::peer_connection::configuration::RTCConfiguration;

const TIMEOUT: Duration = Duration::from_secs(10);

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

async fn peer_connection() -> Arc<webrtc::peer_connection::RTCPeerConnection> {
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
