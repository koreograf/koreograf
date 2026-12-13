use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::json;

use crate::common::*;

const STALE: &str = "2000-01-01T00:00:00Z";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_writer_lock_does_not_stall_authenticated_requests() {
    let harness = TestApp::boot("writer-lock", Options::default());
    if harness.is_postgres() {
        return;
    }
    let (cookie, _team) = harness.sign_in().await;
    let (status, created) = harness
        .call(
            "POST",
            "/api/me/tokens",
            Some(&cookie),
            None,
            Some(json!({"name": "writer-lock"})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let secret = created["secret"].as_str().expect("token").to_string();
    harness
        .execute_sql(&format!(
            "UPDATE sessions SET last_seen_at = '{STALE}';
             UPDATE api_tokens SET last_used_at = '{STALE}';"
        ))
        .await;

    let released = Arc::new(AtomicBool::new(false));
    let (locked_tx, locked_rx) = mpsc::channel();
    let flag = released.clone();
    let state = harness.state.clone();
    let holder = std::thread::spawn(move || {
        let _writer = state.db().expect("writer");
        locked_tx.send(()).expect("locked");
        std::thread::sleep(Duration::from_millis(500));
        flag.store(true, Ordering::SeqCst);
    });
    locked_rx.recv().expect("lock held");

    let mut requests = Vec::new();
    for index in 0..32 {
        let app = harness.app.clone();
        if index % 2 == 0 {
            let cookie = cookie.clone();
            requests.push(tokio::spawn(async move {
                call_full(&app, "GET", "/api/v1/me", Some(&cookie), None, None)
                    .await
                    .status
            }));
        } else {
            let secret = secret.clone();
            requests.push(tokio::spawn(async move {
                call_bearer_team(&app, "GET", "/api/v1/me", &secret, None, None)
                    .await
                    .0
            }));
        }
    }
    let (status, _, _) = request(&harness.app, "GET", "/healthz", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    for request in requests {
        assert_eq!(request.await.expect("request task"), StatusCode::OK);
    }
    assert!(
        !released.load(Ordering::SeqCst),
        "requests waited for the writer lock"
    );
    holder.join().expect("holder");

    let (status, _) = harness
        .call("GET", "/api/v1/me", Some(&cookie), None, None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = harness
        .call_bearer("GET", "/api/v1/me", &secret, None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        harness
            .sql_i64(&format!(
                "SELECT COUNT(*) FROM sessions WHERE last_seen_at = '{STALE}'"
            ))
            .await,
        0
    );
    assert_eq!(
        harness
            .sql_i64(&format!(
                "SELECT COUNT(*) FROM api_tokens WHERE last_used_at = '{STALE}'"
            ))
            .await,
        0
    );
}
