#![allow(clippy::unwrap_used, clippy::expect_used)]
// Test crates use fixed fixture indices and long arrange blocks.
#![allow(
    clippy::indexing_slicing,
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "test crates use fixed fixture indices and long arrange blocks"
)]

mod common;

use axum::http::StatusCode;
use common::{Options, TestApp};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

async fn save_assistant(app: &TestApp, cookie: &str, endpoint: &str, enabled: bool) {
    let body = json!({
        "ldap": {},
        "proxy": {},
        "runner": "local",
        "job_timeout_secs": 60,
        "llm": {
            "enabled": enabled,
            "provider": "ollama",
            "base_url": endpoint,
            "model": "test-model",
            "api_key": "sk-test-secret"
        }
    });
    let (status, body) = app
        .call("PUT", "/api/settings", Some(cookie), None, Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains("sk-test-secret"));
    assert_eq!(body["llm"]["api_key_set"], true);
}

async fn team(app: &TestApp, cookie: &str) -> (String, String) {
    let (status, body) = app
        .call("GET", "/api/teams", Some(cookie), None, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let team = body
        .as_array()
        .and_then(|items| items.first())
        .expect("seeded team");
    (
        team["id"].as_str().unwrap().to_string(),
        team["name"].as_str().unwrap().to_string(),
    )
}

async fn demo_project(app: &TestApp, cookie: &str, team: &str) -> String {
    let (status, body) = app
        .call("GET", "/api/projects", Some(cookie), Some(team), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body.as_array()
        .and_then(|items| items.iter().find(|item| item["name"] == "Demo"))
        .and_then(|item| item["id"].as_str())
        .map(str::to_string)
        .expect("seeded Demo project")
}

async fn stub(body: Value) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let body = body.to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let header_end = loop {
            let mut chunk = [0u8; 1024];
            let read = socket.read(&mut chunk).await.unwrap();
            assert!(read > 0, "client closed before the headers");
            request.extend_from_slice(&chunk[..read]);
            if let Some(index) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                break index + 4;
            }
        };
        let headers = String::from_utf8_lossy(&request[..header_end]).to_ascii_lowercase();
        let length = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        while request.len() < header_end + length {
            let mut chunk = [0u8; 1024];
            let read = socket.read(&mut chunk).await.unwrap();
            assert!(read > 0, "client closed before the body");
            request.extend_from_slice(&chunk[..read]);
        }
        socket.write_all(response.as_bytes()).await.unwrap();
        socket.shutdown().await.unwrap();
        String::from_utf8_lossy(&request).to_string()
    });
    (format!("http://{address}/v1"), handle)
}

fn wire_body(request: &str) -> &str {
    request
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or("")
}

fn tool_calls(calls: &[(&str, Value)]) -> Value {
    let calls = calls
        .iter()
        .enumerate()
        .map(|(index, (name, arguments))| {
            json!({
                "id": format!("call_{}", index + 1),
                "type": "function",
                "function": {"name": name, "arguments": arguments.to_string()}
            })
        })
        .collect::<Vec<_>>();
    json!({
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "",
                "tool_calls": calls
            }
        }]
    })
}

fn tool_call(name: &str, arguments: Value) -> Value {
    tool_calls(&[(name, arguments)])
}

#[tokio::test]
async fn a_viewer_cannot_launch_through_chat() {
    let harness = TestApp::boot("viewer-launch", Options::default());
    let admin = harness.login("admin", "test-admin-pass").await;
    let (team, _) = team(&harness, &admin).await;
    let (status, body) = harness
        .call(
            "POST",
            "/api/users",
            Some(&admin),
            None,
            Some(json!({
                "username": "viewer",
                "password": "viewer-pass",
                "display_name": "Viewer",
                "is_admin": false
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = harness
        .call(
            "POST",
            &format!("/api/teams/{team}/members"),
            Some(&admin),
            None,
            Some(json!({"username": "viewer", "role": "viewer"})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (endpoint, server) = stub(tool_call(
        "launch_template",
        json!({"id": "template-1", "team_id": team}),
    ))
    .await;
    save_assistant(&harness, &admin, &endpoint, true).await;

    let viewer = harness.login("viewer", "viewer-pass").await;
    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/chat",
            Some(&viewer),
            Some(&team),
            Some(json!({"message": "launch the template"})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "assistant_write_is_forbidden");
    let request = server.await.unwrap();
    assert!(request.contains("launch_template"), "{request}");
    assert!(!wire_body(&request).contains("sk-test-secret"), "{request}");
}

#[tokio::test]
async fn the_saved_flag_turns_the_chat_routes_and_the_entry_off() {
    let harness = TestApp::boot("gate", Options::default());
    let admin = harness.login("admin", "test-admin-pass").await;
    save_assistant(&harness, &admin, "http://127.0.0.1:9/v1", false).await;

    let (status, body) = harness
        .call("GET", "/api/assistant", Some(&admin), None, None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "assistant_is_not_enabled");

    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/chat",
            Some(&admin),
            None,
            Some(json!({"message": "hello"})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "assistant_is_not_enabled");

    let (status, body) = harness
        .call("GET", "/api/settings", Some(&admin), None, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["llm"]["enabled"], false);
    assert!(!body.to_string().contains("sk-test-secret"), "{body}");
}

#[tokio::test]
async fn a_write_round_trip_waits_for_confirmation_and_cancel_changes_nothing() {
    let harness = TestApp::boot("confirm", Options::default());
    let admin = harness.login("admin", "test-admin-pass").await;
    let (team, _) = team(&harness, &admin).await;
    let project = demo_project(&harness, &admin, &team).await;

    let (endpoint, server) = stub(tool_call(
        "sync_project",
        json!({"id": project, "team_id": team}),
    ))
    .await;
    save_assistant(&harness, &admin, &endpoint, true).await;

    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/chat",
            Some(&admin),
            Some(&team),
            Some(json!({"message": "sync the demo project"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["pending_action"]["tool"], "sync_project");
    assert_eq!(body["pending_action"]["target"], "Demo");
    let action = body["pending_action"]["id"].as_str().unwrap().to_string();
    let request = server.await.unwrap();
    assert!(request.contains("sync_project"), "{request}");
    assert!(!wire_body(&request).contains("sk-test-secret"), "{request}");

    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/confirm",
            Some(&admin),
            Some(&team),
            Some(json!({"id": action})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], true);

    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/confirm",
            Some(&admin),
            Some(&team),
            Some(json!({"id": action})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "assistant_action_is_unknown");

    let (endpoint, server) = stub(tool_call(
        "sync_project",
        json!({"id": project, "team_id": team}),
    ))
    .await;
    save_assistant(&harness, &admin, &endpoint, true).await;
    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/chat",
            Some(&admin),
            Some(&team),
            Some(json!({"message": "sync the demo project again"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let canceled = body["pending_action"]["id"].as_str().unwrap().to_string();
    let _ = server.await;

    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/cancel",
            Some(&admin),
            Some(&team),
            Some(json!({"id": canceled})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/confirm",
            Some(&admin),
            Some(&team),
            Some(json!({"id": canceled})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "assistant_action_is_unknown");
}

#[tokio::test]
async fn assistant_endpoints_return_the_documented_shape() {
    let harness = TestApp::boot("assistant-shape", Options::default());
    let admin = harness.login("admin", "test-admin-pass").await;
    let (team, team_name) = team(&harness, &admin).await;
    let project = demo_project(&harness, &admin, &team).await;

    save_assistant(&harness, &admin, "http://127.0.0.1:9/v1", true).await;
    let (status, body) = harness
        .call("GET", "/api/v1/assistant", Some(&admin), None, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"enabled": true, "model": "test-model", "provider": "ollama"})
    );
    assert!(!body.to_string().contains("sk-test-secret"), "{body}");

    let (endpoint, server) =
        stub(json!({"choices": [{"message": {"content": "Hello shape"}}]})).await;
    save_assistant(&harness, &admin, &endpoint, true).await;
    let (status, body) = harness
        .call(
            "POST",
            "/api/v1/assistant/chat",
            Some(&admin),
            Some(&team),
            Some(json!({"message": "hello"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"answer": "Hello shape"}));
    assert!(!body.to_string().contains("sk-test-secret"), "{body}");
    let request = server.await.unwrap();
    assert!(!wire_body(&request).contains("sk-test-secret"), "{request}");

    let (endpoint, server) = stub(tool_call(
        "sync_project",
        json!({"id": project, "team_id": team}),
    ))
    .await;
    save_assistant(&harness, &admin, &endpoint, true).await;
    let (status, body) = harness
        .call(
            "POST",
            "/api/v1/assistant/chat",
            Some(&admin),
            Some(&team),
            Some(json!({"message": "sync the demo project"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "answer": "",
            "pending_action": {
                "id": body["pending_action"]["id"].clone(),
                "tool": "sync_project",
                "target": "Demo",
                "team": team_name,
                "arguments": {
                    "id": project.clone(),
                    "team_id": team.clone(),
                },
            },
        })
    );
    assert!(!body.to_string().contains("sk-test-secret"), "{body}");
    let action = body["pending_action"]["id"].as_str().unwrap().to_string();
    let request = server.await.unwrap();
    assert!(!wire_body(&request).contains("sk-test-secret"), "{request}");

    let (status, body) = harness
        .call(
            "POST",
            "/api/v1/assistant/confirm",
            Some(&admin),
            Some(&team),
            Some(json!({"id": action})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"ok": true}));

    let (endpoint, server) = stub(tool_call(
        "sync_project",
        json!({"id": project, "team_id": team}),
    ))
    .await;
    save_assistant(&harness, &admin, &endpoint, true).await;
    let (status, body) = harness
        .call(
            "POST",
            "/api/v1/assistant/chat",
            Some(&admin),
            Some(&team),
            Some(json!({"message": "sync the demo project again"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let action = body["pending_action"]["id"].as_str().unwrap().to_string();
    let _ = server.await;

    let (status, body) = harness
        .call(
            "POST",
            "/api/v1/assistant/cancel",
            Some(&admin),
            Some(&team),
            Some(json!({"id": action})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"ok": true}));
}

#[tokio::test]
async fn two_write_calls_are_rejected_as_ambiguous() {
    let harness = TestApp::boot("ambiguous-write", Options::default());
    let admin = harness.login("admin", "test-admin-pass").await;
    let (team, _) = team(&harness, &admin).await;
    let project = demo_project(&harness, &admin, &team).await;

    let (endpoint, server) = stub(tool_calls(&[
        (
            "sync_project",
            json!({"id": project, "team_id": team.clone()}),
        ),
        (
            "sync_project",
            json!({"id": project, "team_id": team.clone()}),
        ),
    ]))
    .await;
    save_assistant(&harness, &admin, &endpoint, true).await;

    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/chat",
            Some(&admin),
            Some(&team),
            Some(json!({"message": "two actions"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "assistant_action_is_ambiguous");
    assert!(body.get("pending_action").is_none(), "{body}");
    let _ = server.await;
}

#[tokio::test]
async fn an_unknown_write_target_produces_no_confirmation() {
    let harness = TestApp::boot("unknown-target", Options::default());
    let admin = harness.login("admin", "test-admin-pass").await;
    let (team, _) = team(&harness, &admin).await;

    let (endpoint, server) = stub(tool_call(
        "sync_project",
        json!({"id": "missing-project", "team_id": team.clone()}),
    ))
    .await;
    save_assistant(&harness, &admin, &endpoint, true).await;

    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/chat",
            Some(&admin),
            Some(&team),
            Some(json!({"message": "sync a project that does not exist"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "assistant_target_not_found");
    assert!(body.get("pending_action").is_none(), "{body}");
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_confirmed_launch_shows_arguments_and_records_the_assistant_trigger() {
    let harness = TestApp::boot("assistant-launch", Options::default());
    let admin = harness.login("admin", "test-admin-pass").await;
    let (team, team_name) = team(&harness, &admin).await;

    let (status, template) = harness
        .call(
            "POST",
            "/api/templates",
            Some(&admin),
            Some(&team),
            Some(json!({
                "name": "Assistant launch",
                "tool": "shell",
                "spec": {"script": "#!/bin/sh\nexit 0\n"},
                "prompt_on_launch": true,
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();

    let arguments = json!({
        "id": template_id,
        "team_id": team,
        "extra_vars": {
            "heal_action": "restart",
            "api_password": "raw-assistant-secret",
        },
        "limit": "web",
        "tags": "deploy",
    });
    let (endpoint, server) = stub(tool_call("launch_template", arguments.clone())).await;
    save_assistant(&harness, &admin, &endpoint, true).await;

    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/chat",
            Some(&admin),
            Some(&team),
            Some(json!({"message": "launch the maintenance template"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let action = &body["pending_action"];
    assert_eq!(action["tool"], "launch_template", "{body}");
    assert_eq!(action["target"], "Assistant launch", "{body}");
    assert_eq!(action["team"], team_name.as_str(), "{body}");
    let args = &action["arguments"];
    assert_eq!(args["id"], template_id.as_str(), "{body}");
    assert_eq!(args["team_id"], team.as_str(), "{body}");
    assert_eq!(args["extra_vars"]["heal_action"], "restart", "{body}");
    assert_eq!(args["extra_vars"]["api_password"], "[redacted]", "{body}");
    assert_eq!(args["limit"], "web", "{body}");
    assert_eq!(args["tags"], "deploy", "{body}");
    assert!(!body.to_string().contains("raw-assistant-secret"), "{body}");
    let _ = server.await;

    let action = action["id"].as_str().unwrap().to_string();
    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/confirm",
            Some(&admin),
            Some(&team),
            Some(json!({"id": action})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, listed) = harness
        .call(
            "GET",
            &format!("/api/jobs?template_id={template_id}"),
            Some(&admin),
            Some(&team),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let items = listed["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(items.len(), 1, "{listed}");
    assert_eq!(items[0]["trigger"], "assistant", "{listed}");
    assert_eq!(items[0]["extra_vars"]["heal_action"], "restart", "{listed}");
    let first_job = items[0]["id"].as_str().unwrap().to_string();

    let (endpoint, server) = stub(tool_call("launch_template", arguments)).await;
    save_assistant(&harness, &admin, &endpoint, true).await;
    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/chat",
            Some(&admin),
            Some(&team),
            Some(json!({"message": "launch it again without the values"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let action = body["pending_action"]["id"].as_str().unwrap().to_string();
    let _ = server.await;
    let (status, body) = harness
        .call(
            "POST",
            "/api/assistant/confirm",
            Some(&admin),
            Some(&team),
            Some(json!({"id": action, "without_values": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, listed) = harness
        .call(
            "GET",
            &format!("/api/jobs?template_id={template_id}"),
            Some(&admin),
            Some(&team),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let items = listed["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(items.len(), 2, "{listed}");
    let second = items
        .iter()
        .find(|job| job["id"].as_str() != Some(first_job.as_str()))
        .expect("second job");
    assert_eq!(second["trigger"], "assistant", "{listed}");
    assert_eq!(second["extra_vars"], json!({}), "{listed}");
}
