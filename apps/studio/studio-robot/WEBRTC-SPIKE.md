# WebRTC LAN transport spike

**Status: compiled and tested in process; never run against a robot.** No live
connection is claimed. The `webrtc` feature is off by default and nothing in
`studio-app` wires this transport up yet.

## What this is

`studio-robot/src/transport/webrtc.rs` implements `ControlTransport` over a
WebRTC data channel, behind the `webrtc` Cargo feature. It follows the LAN flow
in [`docs/design/remote-webrtc.md`](../../../../docs/design/remote-webrtc.md):

1. connect to `ws://<robot>:8443` (`ws://` pass-through allowed for another port);
2. read `welcome` and keep the assigned `peerId`;
3. send `list`, choose the first producer, and read `meta.api_version` and
   `meta.rotate` when present;
4. send `startSession` and read `sessionStarted` (`sessionId`);
5. read the producer's `peer{sdp:{type:"offer",sdp}}`, set it as the remote
   description, create and send an answer, and trickle `peer{ice}` both ways;
6. accept the `control` data channel the robot creates, and carry one JSON-RPC
   object per text frame.

`SessionInfo.peer_id` is the id from `welcome`; `api_version` and `rotate` come
from the producer's `meta` and stay `None` when the signalling does not send
them.

The message parser and handshake are a pure state machine, separate from the
socket and from `webrtc` types, so both are unit-tested without a robot.

### Dependencies

| crate | version | why |
|---|---|---|
| `webrtc` | `0.14.0` | pure-Rust Pion port: ICE, DTLS, SCTP, data channels |
| `tokio-tungstenite` | `0.30` | signalling WebSocket (already in the workspace lock via `mediad`) |
| `futures-util` | `0.3` | `StreamExt`/`SinkExt` over the split socket |

The `webrtc` graph resolves offline from the local registry cache and compiles
on the workspace's pinned `rustc 1.89.0`. Adding the dependency updates
`Cargo.lock`; that generated change is part of the commit.

## What was run, and what happened

All commands were run from the worktree root.

| command | result |
|---|---|
| `cargo check -p studio-robot --features webrtc --offline` | **passed** |
| `cargo test -p studio-robot --features webrtc --offline` | **passed**: 19 unit tests, 7 existing RPC tests, 1 loopback test; hardware test ignored |
| `cargo clippy -p studio-robot --features webrtc --all-targets --offline -- -D warnings` | **passed** |
| `cargo fmt --all -- --check` | **passed** |

### Unit tests (run)

The 19 tests beside the implementation cover:

- `welcome` peer id; `list` producer ids and `meta` with `api_version` as both a
  number and a string (the GStreamer `GstStructure` path sends a string);
- `sessionStarted`; SDP offer parsing; ICE parsing; `endSession`;
- rejection of an answer, a `peer` with neither `sdp` nor `ice`, a message with
  no `type`, and negotiation before the producer list;
- the full handshake sequence `welcome → list → startSession → sessionStarted →
  offer`, including an offer that arrives before `sessionStarted`;
- an empty producer list becoming a transport error (`1001`), and a signalling
  `error` becoming a rejection (`2003`);
- the shared post-negotiation message classification: ICE and `endSession` are
  kept, everything else is ignored, and a signalling `error` is a `2003`
  refusal on **both** the wait for `control` and the reader that outlives it.

### In-process DTLS/SCTP test (run)

`tests/webrtc.rs::webrtc_crate_completes_dtls_and_sctp` creates two
`webrtc`-crate peer connections in one process, exchanges offer/answer, waits
for ICE gathering, opens a reliable `control` data channel and sends a text
frame across it. **It passes in about 0.24 s.** This proves the crate completes
ICE, DTLS and SCTP on this machine.

It does **not** prove interoperability with GStreamer's `webrtcsink`.

### Hardware smoke test (not run)

`tests/webrtc.rs::control_channel_reaches_the_robot_api` is `#[ignore]`. It
opens a real session, sends `system.info` over `control`, and reads the reply:

```text
STUDIO_ROBOT=duck.local cargo test -p studio-robot --features webrtc \
    --test webrtc -- --ignored --nocapture
```

No robot was attached, so this test has not run. It is the first thing to run
against hardware.

## Can the `webrtc` crate complete DTLS?

**Yes, against another `webrtc` peer on this machine** — the loopback test above
is the evidence.

**Unproven against `webrtcsink`.** The only missing piece is the sender: the
robot's `mediad` uses GStreamer's `webrtcsink`/`webrtcbin`, not the `webrtc`
crate, and SDP dialect, DTLS role/fingerprint and ICE behaviour only meet on a
real session. That is exactly what the ignored test proves or refutes, and it
has not been run.

If the hardware test fails, the categories to check, in order, are:

1. the answer rejected because of the bundled video m-line (this spike registers
   default codecs so the video m-line is accepted and its RTP dropped; a
   rejection would point at BUNDLE rewriting instead);
2. DTLS certificate/fingerprint or role mismatch;
3. no usable host candidate (both ends must reach each other on the LAN);
4. text-frame framing — `mediad` listens on `on-message-string`, which matches
   `send_text` here, but this has not been exercised end to end.

## Why `gstreamer-rs` is the fallback

`docs/design/studio-app-design.md` already names it: if the `webrtc` crate
cannot complete DTLS with the robot, the client moves to `gstreamer-rs`, which
is the robot's own stack. The trade is the one `remote-webrtc.md` §10 records:
`gstreamer-rs` is a pkg-config dependency, so it needs the target's headers and
libraries and is materially harder to build on a laptop and cross-compile, but
it removes an entire interoperability surface by using the same implementation
as `mediad`.

This spike does not make that move. It establishes that the pure-Rust option
compiles, speaks the signalling protocol, and completes DTLS with itself; only
the hardware test can settle whether it completes DTLS with the robot.

## Deliberately not in this spike

- TURN/relay candidates: the LAN path is host candidates only
  (`remote-webrtc.md` §12 defers the bridge).
- Authentication: the robot's local signalling server has none
  (`remote-webrtc.md` §4).
- The `teleop` channel, multiple peers, and video consumption: only `control` is
  used, per `remote-webrtc.md` §2 and §6.
- Reconnection: a closed session stays closed; the RPC client reports it.
