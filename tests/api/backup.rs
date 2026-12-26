use axum::body::{Body, Bytes};
use axum::http::Request;
use axum::http::StatusCode;
use http_body_util::BodyExt;
use serde_json::json;
use std::io::{Cursor, Read, Write};
use std::pin::Pin;
use std::task::{Context, Poll};
use tower::ServiceExt;

use crate::common::{call_cookie as call, call_raw_headers as call_raw};

use crate::common::*;

const UPLOAD_LIMIT: usize = 256 * 1024 * 1024;

struct OversizedUpload;

impl http_body::Body for OversizedUpload {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        Poll::Ready(Some(Ok(http_body::Frame::data(Bytes::from(vec![
            b'x';
            UPLOAD_LIMIT
                + 1
        ])))))
    }

    fn is_end_stream(&self) -> bool {
        false
    }
}

fn replace_database(archive: &[u8], database: &[u8]) -> Vec<u8> {
    let mut input = zip::ZipArchive::new(Cursor::new(archive)).expect("archive");
    let mut files = Vec::new();
    for index in 0..input.len() {
        let mut file = input.by_index(index).expect("entry");
        let name = file.name().expect("entry name").to_string();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).expect("entry body");
        if name == "koreograf.db" {
            bytes = database.to_vec();
        }
        files.push((name, bytes));
    }
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in &files {
            writer.start_file(name, options).expect("file");
            writer.write_all(bytes).expect("write");
        }
        writer.finish().expect("finish");
    }
    cursor.into_inner()
}

#[tokio::test(flavor = "multi_thread")]
async fn admin_responses_have_the_documented_shape() {
    let harness = TestApp::boot("admin-shape", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

    let (status, me, cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let cookie = cookie.expect("session cookie");

    let (status, maintenance, _) = call(&app, "GET", "/api/v1/maintenance", None, None, None).await;
    assert_eq!(status, StatusCode::OK, "{maintenance}");
    assert_eq!(maintenance, json!({"active": false, "since": null}));

    let (status, archive, _) = call_raw(
        &app,
        "GET",
        "/api/v1/admin/backup",
        Some(&cookie),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(archive.starts_with(b"PK"), "zip magic");

    let (status, restored, headers) = call_raw(
        &app,
        "POST",
        "/api/v1/admin/backup",
        Some(&cookie),
        &[("x-restore-confirm", "ERSETZEN")],
        Some(archive),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&restored)
    );
    let restored: serde_json::Value = serde_json::from_slice(&restored).expect("restore body");
    let engine = if harness.is_postgres() {
        "postgresql"
    } else {
        "sqlite"
    };
    assert_eq!(
        restored,
        json!({
            "restored": true,
            "engine": engine,
            "previous": "restore-previous.zip"
        })
    );
    assert!(!restored.to_string().contains("secret.key"), "{restored}");
    assert!(!restored.to_string().contains("koreograf.db"), "{restored}");
    let set_cookie = headers
        .get("set-cookie")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    assert!(set_cookie.contains("Max-Age=0"), "{set_cookie}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn admin_backup_roundtrip_replaces_the_installation() {
    let harness = TestApp::boot("backup-http", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

    let (status, _, _) = call(&app, "GET", "/js/main.js", None, None, None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, me, cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let cookie = cookie.expect("session cookie");

    let (status, archive, headers) =
        call_raw(&app, "GET", "/api/admin/backup", Some(&cookie), &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("application/zip")
    );
    assert!(archive.starts_with(b"PK"), "zip magic");

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/organizations",
        Some(&cookie),
        None,
        Some(json!({"name": "NurKurz"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        None,
        Some(json!({
            "username": "viewer",
            "password": "viewer-pass",
            "display_name": "Viewer"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, viewer, viewer_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "viewer", "password": "viewer-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer}");
    let viewer_cookie = viewer_cookie.expect("viewer cookie");
    let (status, denied, _) = call_raw(
        &app,
        "GET",
        "/api/admin/backup",
        Some(&viewer_cookie),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!denied
        .windows(b"secret.key".len())
        .any(|window| window == b"secret.key"));

    let (status, rejected, _) = call_raw(
        &app,
        "POST",
        "/api/admin/backup",
        Some(&cookie),
        &[],
        Some(archive.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let rejected = String::from_utf8_lossy(&rejected);
    assert!(
        rejected.contains("confirm_the_replacement_with_ersetzen"),
        "{rejected}"
    );

    let (status, orgs, _) =
        call(&app, "GET", "/api/organizations", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{orgs}");
    assert!(orgs
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["name"] == "NurKurz"));

    let (status, restored, headers) = call_raw(
        &app,
        "POST",
        "/api/admin/backup",
        Some(&cookie),
        &[("x-restore-confirm", "ERSETZEN")],
        Some(archive),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&restored)
    );
    assert!(String::from_utf8_lossy(&restored).contains("\"restored\":true"));
    let set_cookie = headers
        .get("set-cookie")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    assert!(set_cookie.contains("Max-Age=0"), "{set_cookie}");

    let (status, orgs, _) =
        call(&app, "GET", "/api/organizations", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{orgs}");
    assert!(orgs
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["name"] != "NurKurz"));
    assert!(std::path::Path::new(&dir)
        .join("restore-previous.zip")
        .is_file());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn restore_refuses_a_corrupt_database_with_a_specific_error() {
    let harness = TestApp::boot("backup-corrupt-db", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

    let (status, me, cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let cookie = cookie.expect("session cookie");

    let (status, archive, _) = call_raw(
        &app,
        "GET",
        "/api/v1/admin/backup",
        Some(&cookie),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let corrupt = replace_database(&archive, b"this is not a sqlite database");

    let (status, rejected, _) = call_raw(
        &app,
        "POST",
        "/api/v1/admin/backup",
        Some(&cookie),
        &[("x-restore-confirm", "ERSETZEN")],
        Some(corrupt),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "{}",
        String::from_utf8_lossy(&rejected)
    );
    let rejected: serde_json::Value = serde_json::from_slice(&rejected).expect("error body");
    assert_eq!(rejected["error"], "the_database_in_the_backup_is_damaged");
    assert!(!std::path::Path::new(&dir)
        .join("restore-previous.zip")
        .exists());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn restore_refuses_an_upload_over_the_limit_with_the_size() {
    let harness = TestApp::boot("backup-too-large", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

    let (status, me, cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let cookie = cookie.expect("session cookie");

    let request = Request::builder()
        .method("POST")
        .uri("/api/v1/admin/backup")
        .header("cookie", &cookie)
        .header("host", "example.test")
        .header("origin", "http://example.test")
        .header("x-restore-confirm", "ERSETZEN")
        .body(Body::new(OversizedUpload))
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&body).expect("error body");
    assert_eq!(body["error"], "the_backup_is_too_large");
    assert_eq!(body["vars"]["limit"], "256 MiB");

    let _ = std::fs::remove_dir_all(&dir);
}

async fn admin_session(app: &axum::Router) -> (String, String) {
    let (status, me, cookie) = call(
        app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let cookie = cookie.expect("session cookie");
    let team = me["teams"][0]["id"].as_str().expect("team").to_string();
    (cookie, team)
}

async fn download_backup(app: &axum::Router, cookie: &str) -> Vec<u8> {
    let (status, archive, _) =
        call_raw(app, "GET", "/api/v1/admin/backup", Some(cookie), &[], None).await;
    assert_eq!(status, StatusCode::OK);
    archive
}

async fn create_ssh_credential(
    app: &axum::Router,
    cookie: &str,
    team: &str,
    name: &str,
    password: &str,
) -> String {
    let (status, created, _) = call(
        app,
        "POST",
        "/api/v1/credentials",
        Some(cookie),
        Some(team),
        Some(json!({
            "name": name,
            "kind": "ssh",
            "secret": {"username": "deploy", "password": password}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    created["id"].as_str().expect("id").to_string()
}

async fn credential_password_is_set(app: &axum::Router, cookie: &str, team: &str, id: &str) {
    let (status, one, _) = call(
        app,
        "GET",
        &format!("/api/v1/credentials/{id}"),
        Some(cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["set"], json!(["password"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn restore_installs_the_key_from_the_backup() {
    let source = TestApp::boot("backup-src-key", Options::default());
    let (source_cookie, source_team) = admin_session(&source.app).await;
    let source_id = create_ssh_credential(
        &source.app,
        &source_cookie,
        &source_team,
        "Quelle",
        "source-pass",
    )
    .await;
    let archive = download_backup(&source.app, &source_cookie).await;
    let source_key = std::fs::read(source.dir.join("secret.key")).expect("source key");

    let mut target = TestApp::boot("backup-dst-key", Options::default());
    let (target_cookie, target_team) = admin_session(&target.app).await;
    create_ssh_credential(
        &target.app,
        &target_cookie,
        &target_team,
        "Ziel",
        "target-pass",
    )
    .await;
    let (status, restored, _) = call_raw(
        &target.app,
        "POST",
        "/api/v1/admin/backup",
        Some(&target_cookie),
        &[("x-restore-confirm", "ERSETZEN")],
        Some(archive),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&restored)
    );
    assert_eq!(
        std::fs::read(target.dir.join("secret.key")).expect("restored key"),
        source_key
    );
    target.reboot();
    let (cookie, team) = admin_session(&target.app).await;
    credential_password_is_set(&target.app, &cookie, &team, &source_id).await;

    let _ = std::fs::remove_dir_all(&source.dir);
    let _ = std::fs::remove_dir_all(&target.dir);
}

#[cfg(feature = "test-helpers")]
async fn failed_restore_keeps_the_previous_state(label: &str, inject: fn(&std::path::Path)) {
    let source = TestApp::boot(&format!("{label}-src"), Options::default());
    let (source_cookie, _) = admin_session(&source.app).await;
    let archive = download_backup(&source.app, &source_cookie).await;

    let target = TestApp::boot(&format!("{label}-dst"), Options::default());
    let (cookie, team) = admin_session(&target.app).await;
    let credential =
        create_ssh_credential(&target.app, &cookie, &team, "Ziel", "target-pass").await;
    let previous_key = std::fs::read(target.dir.join("secret.key")).expect("target key");
    inject(&target.state.cfg.data_dir);

    let (status, rejected, _) = call_raw(
        &target.app,
        "POST",
        "/api/v1/admin/backup",
        Some(&cookie),
        &[("x-restore-confirm", "ERSETZEN")],
        Some(archive),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "{}",
        String::from_utf8_lossy(&rejected)
    );
    let rejected: serde_json::Value = serde_json::from_slice(&rejected).expect("error body");
    assert_eq!(
        rejected["error"],
        "the_restore_failed_and_the_previous_state_is_in_place"
    );
    assert_eq!(
        std::fs::read(target.dir.join("secret.key")).expect("kept key"),
        previous_key
    );
    assert!(!target.dir.join("secret.key.next").exists());
    credential_password_is_set(&target.app, &cookie, &team, &credential).await;

    let _ = std::fs::remove_dir_all(&source.dir);
    let _ = std::fs::remove_dir_all(&target.dir);
}

#[cfg(feature = "test-helpers")]
#[tokio::test(flavor = "multi_thread")]
async fn restore_rolls_back_when_install_key_fails() {
    failed_restore_keeps_the_previous_state(
        "backup-install-fail",
        koreograf::fail_next_restore_install_key,
    )
    .await;
}

#[cfg(feature = "test-helpers")]
#[tokio::test(flavor = "multi_thread")]
async fn restore_rolls_back_when_replace_cipher_fails() {
    failed_restore_keeps_the_previous_state(
        "backup-cipher-fail",
        koreograf::fail_next_restore_cipher_swap,
    )
    .await;
}
