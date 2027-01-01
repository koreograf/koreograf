use axum::http::StatusCode;
use serde_json::json;

use crate::common::call_cookie as call;
use crate::common::*;

async fn login_admin(app: &axum::Router) -> (String, String) {
    let (status, me, cookie) = call(
        app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let cookie = cookie.expect("session cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();
    (cookie, team)
}

async fn store_ssh_credential(app: &axum::Router, cookie: &str, team: &str) {
    let (status, created, _) = call(
        app,
        "POST",
        "/api/credentials",
        Some(cookie),
        Some(team),
        Some(json!({
            "name": "SSH Passwort",
            "kind": "ssh",
            "secret": {"username": "deploy", "password": "ssh-only-pass"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_secret_key_refuses_reboot_and_keeps_the_file() {
    let mut harness = TestApp::boot("secret-empty", Options::default());
    let path = harness.dir.join("secret.key");
    std::fs::write(&path, b"").unwrap();
    let err = harness.try_reboot().expect_err("empty key must fail boot");
    let text = format!("{err:#}");
    assert!(text.contains("secret.key"), "{text}");
    assert!(!text.contains("ssh-only-pass"), "{text}");
    assert_eq!(std::fs::read(&path).unwrap(), b"");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_secret_key_refuses_reboot_and_keeps_the_file() {
    let mut harness = TestApp::boot("secret-invalid", Options::default());
    let (cookie, team) = login_admin(&harness.app).await;
    store_ssh_credential(&harness.app, &cookie, &team).await;
    let path = harness.dir.join("secret.key");
    let damaged = b"not-a-valid-secret-key";
    std::fs::write(&path, damaged).unwrap();
    let err = harness
        .try_reboot()
        .expect_err("invalid key must fail boot");
    let text = format!("{err:#}");
    assert!(text.contains("secret.key"), "{text}");
    assert!(
        !text.contains("not-a-valid-secret-key"),
        "boot error leaked the file: {text}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), damaged);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_secret_key_refuses_reboot_when_credentials_exist() {
    let mut harness = TestApp::boot("secret-missing", Options::default());
    let (cookie, team) = login_admin(&harness.app).await;
    store_ssh_credential(&harness.app, &cookie, &team).await;
    let path = harness.dir.join("secret.key");
    std::fs::remove_file(&path).unwrap();
    let err = harness
        .try_reboot()
        .expect_err("missing key with credentials must fail boot");
    let text = format!("{err:#}");
    assert!(text.contains("secret.key"), "{text}");
    assert!(text.contains("encrypted values"), "{text}");
    assert!(!path.exists(), "startup must not create a replacement key");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_valid_secret_key_still_boots_and_keeps_credentials_readable() {
    let mut harness = TestApp::boot("secret-valid", Options::default());
    let (cookie, team) = login_admin(&harness.app).await;
    store_ssh_credential(&harness.app, &cookie, &team).await;
    let before = std::fs::read(harness.dir.join("secret.key")).unwrap();
    harness.reboot();
    assert_eq!(
        std::fs::read(harness.dir.join("secret.key")).unwrap(),
        before
    );
    let (cookie, team) = login_admin(&harness.app).await;
    let (status, listed, _) = call(
        &harness.app,
        "GET",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert!(listed
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["name"] == "SSH Passwort"));
}
