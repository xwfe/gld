//! 只在这一条测试链路上截留节点回包；被截留的 ID 只供目标机一侧对账。
use super::*;
use futures_util::StreamExt;
use std::sync::mpsc;
use tokio_tungstenite::{tungstenite::protocol::Role, WebSocketStream};

fn reply_loss_relay(
    port: u16,
    arm: watch::Receiver<()>,
    ready: mpsc::Sender<()>,
    lost: mpsc::Sender<Value>,
) -> TlsRelay {
    TlsRelay::with_forwarder(port, move |mut node, mut hub| {
        let mut arm = arm.clone();
        // 重连不继承旧连接上的丢包指令。
        arm.borrow_and_update();
        let ready = ready.clone();
        let lost = lost.clone();
        async move {
            tokio::select! {
                _ = tokio::io::copy_bidirectional(&mut node, &mut hub) => return,
                signal = arm.changed() => if signal.is_err() { return; }
            }
            // 配对完成且没有在途 RPC。请求方向继续转发原字节；返回方向读完一条
            // WebSocket 文本消息就关闭两端，不把结果（包括 session_id）发给 Hub。
            let (from_node, mut to_node) = tokio::io::split(node);
            let mut replies = WebSocketStream::from_raw_socket(
                tokio::io::join(from_node, tokio::io::sink()),
                Role::Server,
                Some(gld_core::nodes::transport::socket_config()),
            )
            .await;
            if ready.send(()).is_err() {
                return;
            }
            tokio::select! {
                _ = tokio::io::copy(&mut hub, &mut to_node) => {},
                _ = async {
                    while let Some(Ok(frame)) = replies.next().await {
                        if let tokio_tungstenite::tungstenite::Message::Text(text) = frame {
                            let _ = lost.send(serde_json::from_str(&text).expect("node JSON-RPC reply"));
                            return;
                        }
                    }
                } => {},
            }
        }
    })
}

#[test]
fn lost_start_reply_is_unknown_and_reconnect_does_not_replay() {
    let hub = Env::new();
    let machine = Env::new();
    let (arm, signal) = watch::channel(());
    let (ready, armed) = mpsc::channel();
    let (lost, discarded) = mpsc::channel();
    let (client, relay, mut node) = start_workflow(&hub, &machine, AFTER, |port| {
        reply_loss_relay(port, signal, ready, lost)
    });
    let connections = relay.connections();
    arm.send(()).unwrap();
    armed
        .recv_timeout(WAIT)
        .expect("reply loss relay not ready");

    let reply = client.rpc(
        "tools/call",
        json!({
            "name":"exec_command", "arguments":{"workspace":client.workspace,
            "argv":["cargo","test","--locked","--offline"],"yield_time_ms":0,"timeout_ms":90000}
        }),
    );
    let dropped = discarded
        .recv_timeout(WAIT)
        .expect("no node reply was intercepted");
    let accepted = &dropped["result"]["structuredContent"];
    assert_eq!(accepted["ok"], true, "{dropped}");
    assert_eq!(accepted["status"], "running", "{dropped}");
    assert_eq!(
        accepted["command"], "cargo test --locked --offline",
        "{dropped}"
    );
    let session = accepted["session_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .expect("actual start reply has a session ID");

    assert_eq!(reply.status, 200, "{}", reply.body);
    let body = reply.json();
    let result = &body["result"];
    assert_eq!(result["isError"], true, "{body}");
    let response = &result["structuredContent"];
    assert_eq!(response["error"]["code"], "NODE_OUTCOME_UNKNOWN", "{body}");
    assert_eq!(response["error"]["retryable"], false, "{body}");
    let message = response["error"]["message"]
        .as_str()
        .expect("error message");
    assert!(message.contains("outcome is unknown"), "{body}");
    assert!(
        result["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains(message)),
        "MCP text omitted the unknown-outcome warning: {body}"
    );
    assert!(
        response.get("session_id").is_none() && response.get("output_refs").is_none(),
        "{body}"
    );
    assert!(
        !reply.body.contains(session),
        "client received the discarded handle"
    );

    let project = machine.project.path().join("api").canonicalize().unwrap();
    let starts = project.join("starts");
    wait_until("target test did not start", || starts.exists());
    wait_until("project did not reconnect", || {
        relay.connections() > connections && project_online(&client, true)
    });
    // 不借用夹具知道的 ID 查询结果。用无副作用的读取确认新连接真的能转发请求。
    let read = client.call_tool("read_file", json!({"path":"src/value.rs"}));
    assert_eq!(read["content"].as_str().unwrap().trim_end(), AFTER);
    let runs = runs_for(&machine, &project);
    machine.write("api/finish-test", "");
    wait_for_successful_record(&runs, session);
    assert_eq!(std::fs::read(starts).unwrap(), b"start\n");
    assert_eq!(
        std::fs::read_dir(runs).unwrap().count(),
        1,
        "duplicate command session"
    );
    assert!(node.0.as_mut().unwrap().try_wait().unwrap().is_none());
}
