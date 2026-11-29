use axum::http::StatusCode;
use serde_json::{json, Value};

use crate::common::*;

const SECOND_PASSWORD: &str = "second-admin-pass";

async fn create_admin(harness: &TestApp, cookie: &str, username: &str, password: &str) -> String {
    let (status, created) = harness
        .call(
            "POST",
            "/api/users",
            Some(cookie),
            None,
            Some(json!({
                "username": username,
                "password": password,
                "display_name": username,
                "is_admin": true
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    created["id"].as_str().expect("created user id").to_string()
}

async fn token(harness: &TestApp, cookie: &str, name: &str) -> String {
    let (status, created) = harness
        .call(
            "POST",
            "/api/me/tokens",
            Some(cookie),
            None,
            Some(json!({"name": name})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    created["secret"]
        .as_str()
        .expect("token secret")
        .to_string()
}

async fn user_id(harness: &TestApp, username: &str) -> Option<String> {
    harness
        .sql_text(&format!(
            "SELECT id FROM users WHERE username = '{username}'"
        ))
        .await
        .into_iter()
        .next()
}

async fn activate(harness: &TestApp, id: &str) {
    harness
        .execute_sql(&format!(
            "UPDATE users SET is_admin = 1, disabled = 0 WHERE id = '{id}'"
        ))
        .await;
}

async fn active_admins(harness: &TestApp) -> i64 {
    harness
        .sql_i64("SELECT COUNT(*) FROM users WHERE is_admin = 1 AND disabled = 0")
        .await
}

fn assert_no_last_admin_error(status: StatusCode, body: &Value, iteration: usize) {
    assert!(
        !status.is_server_error(),
        "iteration {iteration}: {status} {body}"
    );
    if status == StatusCode::BAD_REQUEST {
        assert_eq!(
            body["error"], "the_last_administrator_stays",
            "iteration {iteration}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_demotions_keep_an_active_admin() {
    let harness = TestApp::boot("last-admin-demote", Options::default());
    let (first_cookie, _) = harness.sign_in().await;
    let (_, me) = harness
        .call("GET", "/api/me", Some(&first_cookie), None, None)
        .await;
    let first_id = me["id"].as_str().expect("admin id").to_string();
    let second_id = create_admin(&harness, &first_cookie, "admin2", SECOND_PASSWORD).await;
    let second_cookie = harness.login("admin2", SECOND_PASSWORD).await;
    let first_token = token(&harness, &first_cookie, "demote").await;
    let second_token = token(&harness, &second_cookie, "demote").await;

    for iteration in 0..200 {
        activate(&harness, &first_id).await;
        activate(&harness, &second_id).await;
        let first_app = harness.app.clone();
        let second_app = harness.app.clone();
        let first_url = format!("/api/users/{second_id}");
        let second_url = format!("/api/users/{first_id}");
        let first_token = first_token.clone();
        let second_token = second_token.clone();
        let (first, second) = tokio::join!(
            tokio::spawn(async move {
                call_bearer(
                    &first_app,
                    "PUT",
                    &first_url,
                    &first_token,
                    Some(json!({
                        "display_name": "Administrator",
                        "is_admin": false,
                        "disabled": false
                    })),
                )
                .await
            }),
            tokio::spawn(async move {
                call_bearer(
                    &second_app,
                    "PUT",
                    &second_url,
                    &second_token,
                    Some(json!({
                        "display_name": "Admin Two",
                        "is_admin": false,
                        "disabled": false
                    })),
                )
                .await
            }),
        );
        let (first_status, first_body) = first.expect("first request");
        let (second_status, second_body) = second.expect("second request");
        assert_no_last_admin_error(first_status, &first_body, iteration);
        assert_no_last_admin_error(second_status, &second_body, iteration);
        let active = active_admins(&harness).await;
        assert!(
            active >= 1,
            "iteration {iteration}: two demotions left no active administrator"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_disables_keep_an_active_admin() {
    let harness = TestApp::boot("last-admin-disable", Options::default());
    let (first_cookie, _) = harness.sign_in().await;
    let (_, me) = harness
        .call("GET", "/api/me", Some(&first_cookie), None, None)
        .await;
    let first_id = me["id"].as_str().expect("admin id").to_string();
    let second_id = create_admin(&harness, &first_cookie, "admin2", SECOND_PASSWORD).await;
    let second_cookie = harness.login("admin2", SECOND_PASSWORD).await;
    let first_token = token(&harness, &first_cookie, "disable").await;
    let second_token = token(&harness, &second_cookie, "disable").await;

    for iteration in 0..200 {
        activate(&harness, &first_id).await;
        activate(&harness, &second_id).await;
        let first_app = harness.app.clone();
        let second_app = harness.app.clone();
        let first_url = format!("/api/users/{second_id}");
        let second_url = format!("/api/users/{first_id}");
        let first_token = first_token.clone();
        let second_token = second_token.clone();
        let (first, second) = tokio::join!(
            tokio::spawn(async move {
                call_bearer(
                    &first_app,
                    "PUT",
                    &first_url,
                    &first_token,
                    Some(json!({
                        "display_name": "Admin Two",
                        "is_admin": true,
                        "disabled": true
                    })),
                )
                .await
            }),
            tokio::spawn(async move {
                call_bearer(
                    &second_app,
                    "PUT",
                    &second_url,
                    &second_token,
                    Some(json!({
                        "display_name": "Administrator",
                        "is_admin": true,
                        "disabled": true
                    })),
                )
                .await
            }),
        );
        let (first_status, first_body) = first.expect("first request");
        let (second_status, second_body) = second.expect("second request");
        assert_no_last_admin_error(first_status, &first_body, iteration);
        assert_no_last_admin_error(second_status, &second_body, iteration);
        let active = active_admins(&harness).await;
        assert!(
            active >= 1,
            "iteration {iteration}: two disables left no active administrator"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_deletes_keep_an_active_admin() {
    let harness = TestApp::boot("last-admin-delete", Options::default());
    let (mut first_cookie, _) = harness.sign_in().await;
    let (_, me) = harness
        .call("GET", "/api/me", Some(&first_cookie), None, None)
        .await;
    let mut first_id = me["id"].as_str().expect("admin id").to_string();
    let mut second_id = create_admin(&harness, &first_cookie, "admin2", SECOND_PASSWORD).await;
    let mut second_cookie = harness.login("admin2", SECOND_PASSWORD).await;

    for iteration in 0..100 {
        match (
            user_id(&harness, "admin").await,
            user_id(&harness, "admin2").await,
        ) {
            (Some(first), Some(second)) => {
                first_id = first;
                second_id = second;
            }
            (None, Some(_)) => {
                first_id = create_admin(&harness, &second_cookie, "admin", ADMIN_PASSWORD).await;
                first_cookie = harness.login("admin", ADMIN_PASSWORD).await;
            }
            (Some(_), None) => {
                second_id = create_admin(&harness, &first_cookie, "admin2", SECOND_PASSWORD).await;
                second_cookie = harness.login("admin2", SECOND_PASSWORD).await;
            }
            (None, None) => panic!("iteration {iteration}: both administrators are gone"),
        }
        activate(&harness, &first_id).await;
        activate(&harness, &second_id).await;
        let first_app = harness.app.clone();
        let second_app = harness.app.clone();
        let first_url = format!("/api/users/{second_id}");
        let second_url = format!("/api/users/{first_id}");
        let first_cookie = first_cookie.clone();
        let second_cookie = second_cookie.clone();
        let (first, second) = tokio::join!(
            tokio::spawn(async move {
                call(
                    &first_app,
                    "DELETE",
                    &first_url,
                    Some(&first_cookie),
                    None,
                    None,
                )
                .await
            }),
            tokio::spawn(async move {
                call(
                    &second_app,
                    "DELETE",
                    &second_url,
                    Some(&second_cookie),
                    None,
                    None,
                )
                .await
            }),
        );
        let (first_status, first_body) = first.expect("first request");
        let (second_status, second_body) = second.expect("second request");
        assert_no_last_admin_error(first_status, &first_body, iteration);
        assert_no_last_admin_error(second_status, &second_body, iteration);
        let active = active_admins(&harness).await;
        assert!(
            active >= 1,
            "iteration {iteration}: two deletes left no active administrator"
        );
    }
}
