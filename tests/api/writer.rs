use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;

use crate::common::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_writer_lock_does_not_stall_authenticated_requests() {
    let harness = TestApp::boot("writer-lock", Options::default());
    if harness.is_postgres() {
        return;
    }
    let (cookie, _team) = harness.sign_in().await;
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
    for _ in 0..32 {
        let app = harness.app.clone();
        let cookie = cookie.clone();
        requests.push(tokio::spawn(async move {
            call_full(&app, "GET", "/api/v1/me", Some(&cookie), None, None).await
        }));
    }
    let (status, _, _) = request(&harness.app, "GET", "/healthz", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    for request in requests {
        let reply = request.await.expect("request task");
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        assert!(reply.body["username"].is_string());
    }
    assert!(
        !released.load(Ordering::SeqCst),
        "requests waited for the writer lock"
    );
    holder.join().expect("holder");
}
