use std::time::Duration;

use serde_json::{Value, json};
use studio_robot::RpcClient;
use studio_robot::transport::FakeTransport;

fn id_of(line: &str) -> u64 {
    serde_json::from_str::<Value>(line).unwrap()["id"]
        .as_u64()
        .unwrap()
}

#[tokio::test]
async fn correlated_reply_resolves() {
    let (transport, handle) = FakeTransport::pair();
    let (client, session) = RpcClient::start(Box::new(transport)).await.unwrap();
    assert_eq!(session, Default::default());

    let responder = handle.clone();
    tokio::spawn(async move {
        let lines = responder.wait_sent(1).await;
        let id = id_of(&lines[0]);
        responder.push(json!({"jsonrpc": "2.0", "id": id, "result": {"ok": true}}).to_string());
    });

    let result = client
        .call("robot.policies", json!({}), Duration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(result, json!({"ok": true}));
}

#[tokio::test]
async fn replies_may_arrive_out_of_order() {
    let (transport, handle) = FakeTransport::pair();
    let (client, _) = RpcClient::start(Box::new(transport)).await.unwrap();

    let responder = handle.clone();
    tokio::spawn(async move {
        let lines = responder.wait_sent(2).await;
        let first = id_of(&lines[0]);
        let second = id_of(&lines[1]);
        responder.push(json!({"jsonrpc": "2.0", "id": second, "result": 2}).to_string());
        responder.push(json!({"jsonrpc": "2.0", "id": first, "result": 1}).to_string());
    });

    let (first, second) = tokio::join!(
        client.call("first", json!({}), Duration::from_secs(1)),
        client.call("second", json!({}), Duration::from_secs(1)),
    );
    assert_eq!(first.unwrap(), json!(1));
    assert_eq!(second.unwrap(), json!(2));
}

#[tokio::test]
async fn late_and_duplicate_replies_are_ignored() {
    let (transport, handle) = FakeTransport::pair();
    let (client, _) = RpcClient::start(Box::new(transport)).await.unwrap();

    let responder = handle.clone();
    tokio::spawn(async move {
        let lines = responder.wait_sent(1).await;
        let id = id_of(&lines[0]);
        responder.push(json!({"jsonrpc": "2.0", "id": 9999, "result": "late"}).to_string());
        responder.push(json!({"jsonrpc": "2.0", "id": id, "result": "first"}).to_string());
        responder.push(json!({"jsonrpc": "2.0", "id": id, "result": "duplicate"}).to_string());
    });

    let result = client
        .call("robot.skills", json!({}), Duration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(result, json!("first"));
}

#[tokio::test]
async fn rpc_error_keeps_code() {
    let (transport, handle) = FakeTransport::pair();
    let (client, _) = RpcClient::start(Box::new(transport)).await.unwrap();

    let responder = handle.clone();
    tokio::spawn(async move {
        let lines = responder.wait_sent(1).await;
        let id = id_of(&lines[0]);
        responder.push(
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": "no such method"}
            })
            .to_string(),
        );
    });

    let error = client
        .call("robot.nope", json!({}), Duration::from_secs(1))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "rpc error -32601: no such method");
}

#[tokio::test]
async fn robot_state_updates_the_watch() {
    let (transport, handle) = FakeTransport::pair();
    let (client, _) = RpcClient::start(Box::new(transport)).await.unwrap();
    let mut state = client.state();

    handle.push(
        json!({
            "jsonrpc": "2.0",
            "method": "robot.state",
            "params": {"mode": "walk"}
        })
        .to_string(),
    );

    state.changed().await.unwrap();
    assert_eq!(state.borrow().clone(), Some(json!({"mode": "walk"})));
    assert_eq!(
        client.last_notification("robot.state").await,
        Some(json!({"mode": "walk"}))
    );
}

#[tokio::test]
async fn timeout_drops_the_pending_entry() {
    let (transport, _handle) = FakeTransport::pair();
    let (client, _) = RpcClient::start(Box::new(transport)).await.unwrap();

    let error = client
        .call("robot.slow", json!({}), Duration::from_millis(20))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("timed out"));
}

#[tokio::test]
async fn a_recorded_session_replays_through_the_client() {
    let (transport, handle) = FakeTransport::pair();
    let (client, _) = RpcClient::start(Box::new(transport)).await.unwrap();
    let mut state = client.state();

    let responder = handle.clone();
    tokio::spawn(async move {
        responder.wait_sent(1).await;
        for line in include_str!("fixtures/session.ndjson").lines() {
            responder.push(line);
        }
    });

    let policies = client
        .call("robot.policies", json!({}), Duration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(policies["mode"], json!("walk"));

    tokio::time::timeout(Duration::from_secs(1), state.changed())
        .await
        .expect("a state frame")
        .unwrap();
    assert_eq!(state.borrow().as_ref().unwrap()["policy"], json!("walk"));
    assert_eq!(
        client.last_notification("media.detections").await,
        Some(json!({"n": 1}))
    );
}

#[tokio::test]
async fn a_closed_transport_fails_pending_calls() {
    let (transport, handle) = FakeTransport::pair();
    let (client, _) = RpcClient::start(Box::new(transport)).await.unwrap();

    let responder = handle.clone();
    tokio::spawn(async move {
        responder.wait_sent(1).await;
        responder.close();
    });

    let error = client
        .call("robot.policies", json!({}), Duration::from_secs(1))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("closed"));
}
