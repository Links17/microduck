use std::time::Duration;

use duck_ipc_proto::{PolicyFetchParams, SkillParams};
use serde_json::{Value, json};
use studio_core::{Error, ErrorCode};
use studio_robot::transport::{FakeHandle, FakeTransport};
use studio_robot::{RobotClient, RpcClient};

fn id_of(line: &str) -> u64 {
    serde_json::from_str::<Value>(line).unwrap()["id"]
        .as_u64()
        .unwrap()
}

async fn started(timeout: Duration) -> (RobotClient, FakeHandle) {
    let (transport, handle) = FakeTransport::pair();
    let (rpc, _session) = RpcClient::start(Box::new(transport)).await.unwrap();
    (RobotClient::with_timeout(rpc, timeout), handle)
}

/// Answer the `index`th line the client wrote.
async fn answer(handle: &FakeHandle, index: usize, result: Value) {
    let lines = handle.wait_sent(index + 1).await;
    let id = id_of(&lines[index]);
    handle.push(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string());
}

async fn sent_line(handle: &FakeHandle, index: usize) -> Value {
    let lines = handle.wait_sent(index + 1).await;
    serde_json::from_str(&lines[index]).unwrap()
}

#[tokio::test]
async fn policies_sends_the_typed_method_and_decodes_the_reply() {
    let (client, handle) = started(Duration::from_secs(1)).await;
    let responder = handle.clone();
    tokio::spawn(async move {
        answer(
            &responder,
            0,
            json!({"mode": "walk", "enabled": true, "slots": [], "skills": ["bow"]}),
        )
        .await;
    });

    let result = client.policies().await.unwrap();
    assert_eq!(result.mode, "walk");
    assert!(result.enabled);
    assert_eq!(result.skills, vec!["bow".to_owned()]);

    let line = sent_line(&handle, 0).await;
    assert_eq!(line["method"], "robot.policies");
    assert_eq!(line["params"], json!({}));
}

#[tokio::test]
async fn skills_sends_the_typed_method_and_decodes_the_reply() {
    let (client, handle) = started(Duration::from_secs(1)).await;
    let responder = handle.clone();
    tokio::spawn(async move {
        answer(
            &responder,
            0,
            json!({"skills": [], "built_in": ["sit_toggle"]}),
        )
        .await;
    });

    let result = client.skills().await.unwrap();
    assert_eq!(result.built_in, vec!["sit_toggle".to_owned()]);

    let line = sent_line(&handle, 0).await;
    assert_eq!(line["method"], "robot.skills");
    assert_eq!(line["params"], json!({}));
}

#[tokio::test]
async fn set_skill_sends_its_params() {
    let (client, handle) = started(Duration::from_secs(1)).await;
    let responder = handle.clone();
    tokio::spawn(async move {
        answer(&responder, 0, json!({"accepted": true})).await;
    });

    let params = SkillParams {
        name: "polite-bow".to_owned(),
        duration: Some(1.5),
        ..SkillParams::default()
    };
    let result = client.set_skill(params).await.unwrap();
    assert!(result.accepted);

    let line = sent_line(&handle, 0).await;
    assert_eq!(line["method"], "robot.setSkill");
    assert_eq!(
        line["params"],
        json!({"name": "polite-bow", "duration": 1.5})
    );
}

#[tokio::test]
async fn run_skill_sends_the_skill_name() {
    let (client, handle) = started(Duration::from_secs(1)).await;
    let responder = handle.clone();
    tokio::spawn(async move {
        answer(&responder, 0, json!({"accepted": true})).await;
    });

    let result = client.run_skill("ground_pick").await.unwrap();
    assert!(result.accepted);

    let line = sent_line(&handle, 0).await;
    assert_eq!(line["method"], "robot.do");
    assert_eq!(line["params"], json!({"skill": "ground_pick"}));
}

#[tokio::test]
async fn stop_relax_and_init_send_empty_params() {
    let (client, handle) = started(Duration::from_secs(1)).await;
    let responder = handle.clone();
    tokio::spawn(async move {
        for index in 0..3 {
            answer(&responder, index, json!({"accepted": true})).await;
        }
    });

    assert!(client.stop().await.unwrap().accepted);
    assert!(client.relax().await.unwrap().accepted);
    assert!(client.init().await.unwrap().accepted);

    for (index, method) in ["robot.stop", "robot.relax", "robot.init"]
        .into_iter()
        .enumerate()
    {
        let line = sent_line(&handle, index).await;
        assert_eq!(line["method"], method);
        assert_eq!(line["params"], json!({}));
    }
}

#[tokio::test]
async fn fetch_policy_sends_its_params_and_decodes_the_reply() {
    let (client, handle) = started(Duration::from_secs(1)).await;
    let responder = handle.clone();
    tokio::spawn(async move {
        answer(
            &responder,
            0,
            json!({
                "path": "/var/lib/robot/policies/policy.onnx",
                "repo": "RemiFabre/microduck-flamingo-cycle",
                "revision": "v2",
                "file": "policy.onnx"
            }),
        )
        .await;
    });

    let params = PolicyFetchParams {
        repo: "RemiFabre/microduck-flamingo-cycle".to_owned(),
        revision: Some("v2".to_owned()),
        file: None,
    };
    let result = client.fetch_policy(params).await.unwrap();
    assert_eq!(result.path, "/var/lib/robot/policies/policy.onnx");
    assert_eq!(result.revision, "v2");

    let line = sent_line(&handle, 0).await;
    assert_eq!(line["method"], "policy.fetch");
    assert_eq!(
        line["params"],
        json!({
            "repo": "RemiFabre/microduck-flamingo-cycle",
            "revision": "v2",
            "file": null
        })
    );
}

#[tokio::test]
async fn an_rpc_error_keeps_the_robot_code() {
    let (client, handle) = started(Duration::from_secs(1)).await;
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

    let error = client.policies().await.unwrap_err();
    assert_eq!(error.code(), ErrorCode::RpcRejected);
    match error {
        Error::Rpc { code, message } => {
            assert_eq!(code, -32601);
            assert_eq!(message, "no such method");
        }
        other => panic!("expected an rpc error, got {other:?}"),
    }
}

#[tokio::test]
async fn a_call_with_no_answer_times_out() {
    let (client, _handle) = started(Duration::from_millis(20)).await;

    let error = client.stop().await.unwrap_err();
    assert_eq!(error.code(), ErrorCode::RpcTimeout);
    assert!(matches!(error, Error::Timeout(method) if method == "robot.stop"));
}

#[tokio::test]
async fn a_result_of_the_wrong_shape_is_a_protocol_error() {
    let (client, handle) = started(Duration::from_secs(1)).await;
    let responder = handle.clone();
    tokio::spawn(async move {
        answer(&responder, 0, json!({"accepted": "not a boolean"})).await;
    });

    let error = client.stop().await.unwrap_err();
    assert_eq!(error.code(), ErrorCode::ProtocolMalformed);
    assert!(error.to_string().contains("robot.stop"));
}
