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
    let (status, maintenance, _) = call(&app, "GET", "/api/v1/maintenance", None, None, None).await;
    assert_eq!(status, StatusCode::OK, "{maintenance}");
    assert_eq!(maintenance["active"], false);

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "test-helpers")]
struct RestorePauseRelease(koreograf::Shared);

#[cfg(feature = "test-helpers")]
impl Drop for RestorePauseRelease {
    fn drop(&mut self) {
        koreograf::release_restore_pause_for_test(&self.0);
    }
}

#[cfg(feature = "test-helpers")]
#[tokio::test(flavor = "multi_thread")]
async fn restore_refuses_starts_after_the_busy_check() {
    let harness = TestApp::boot("backup-restore-race", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let state = harness.state.clone();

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
    let team = me["teams"][0]["id"].as_str().expect("team").to_string();

    let (status, templates, _) = call(
        &app,
        "GET",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{templates}");
    let template_id = templates
        .as_array()
        .expect("templates")
        .iter()
        .find(|item| item["name"] == "Healthcheck")
        .expect("healthcheck")["id"]
        .as_str()
        .expect("template id")
        .to_string();

    let (status, workflows, _) = call(
        &app,
        "GET",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{workflows}");
    let workflow_id = workflows
        .as_array()
        .expect("workflows")
        .iter()
        .find(|item| item["name"] == "Self-Heal Ablauf")
        .expect("workflow")["id"]
        .as_str()
        .expect("workflow id")
        .to_string();

    let (status, hooks, _) =
        call(&app, "GET", "/api/hooks", Some(&cookie), Some(&team), None).await;
    assert_eq!(status, StatusCode::OK, "{hooks}");
    let hook = hooks
        .as_array()
        .expect("hooks")
        .iter()
        .find(|item| item["name"] == "DiskSpaceLow")
        .expect("hook");
    let hook_id = hook["id"].as_str().expect("hook id").to_string();
    let token = hook["token"].as_str().expect("hook token").to_string();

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

    koreograf::arm_restore_pause_for_test(&state);
    let _release = RestorePauseRelease(state.clone());
    let restore_app = app.clone();
    let restore_cookie = cookie.clone();
    let restore = tokio::spawn(async move {
        call_raw(
            &restore_app,
            "POST",
            "/api/v1/admin/backup",
            Some(&restore_cookie),
            &[("x-restore-confirm", "ERSETZEN")],
            Some(archive),
        )
        .await
    });
    let pause_state = state.clone();
    let paused =
        tokio::task::spawn_blocking(move || koreograf::wait_restore_paused_for_test(&pause_state))
            .await
            .expect("pause wait");
    assert!(paused, "restore did not pause after the busy check");

    let (status, maintenance, _) = call(&app, "GET", "/api/v1/maintenance", None, None, None).await;
    assert_eq!(status, StatusCode::OK, "{maintenance}");
    assert_eq!(maintenance["active"], true);

    let (status, launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{launched}");
    assert_eq!(launched["error"], "maintenance_mode_is_active");

    let (status, workflow, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{workflow}");
    assert_eq!(workflow["error"], "maintenance_mode_is_active");

    let (status, delivered, _) = call(
        &app,
        "POST",
        &format!("/hooks/{hook_id}/{token}"),
        None,
        None,
        Some(json!({
            "alerts": [{
                "status": "firing",
                "labels": {"alertname": "DiskSpaceLow"}
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{delivered}");
    assert_eq!(delivered["error"], "maintenance_mode_is_active");

    let queued = koreograf::queue_pending_job_for_test(&state, &team).expect("queue");
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    assert_eq!(
        koreograf::job_status_for_test(&state, &queued)
            .expect("status")
            .as_deref(),
        Some("pending")
    );

    drop(_release);
    let (status, restored, _) = restore.await.expect("restore task");
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&restored)
    );
    let (status, maintenance, _) = call(&app, "GET", "/api/v1/maintenance", None, None, None).await;
    assert_eq!(status, StatusCode::OK, "{maintenance}");
    assert_eq!(maintenance["active"], false);

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "test-helpers")]
struct RestoreEnterPauseRelease(koreograf::Shared);

#[cfg(feature = "test-helpers")]
impl Drop for RestoreEnterPauseRelease {
    fn drop(&mut self) {
        koreograf::release_restore_enter_pause_for_test(&self.0);
    }
}

#[cfg(feature = "test-helpers")]
async fn login_admin(app: &axum::Router) -> (String, String) {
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

#[cfg(feature = "test-helpers")]
async fn shell_template(
    app: &axum::Router,
    cookie: &str,
    team: &str,
    name: &str,
    script: &str,
) -> String {
    let (status, template, _) = call(
        app,
        "POST",
        "/api/templates",
        Some(cookie),
        Some(team),
        Some(json!({
            "name": name,
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": script}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    template["id"].as_str().expect("template id").to_string()
}

#[cfg(feature = "test-helpers")]
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_restore_does_not_fail_a_running_workflow() {
    let harness = TestApp::boot("backup-restore-workflow", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let state = harness.state.clone();
    let (cookie, team) = login_admin(&app).await;
    let first = shell_template(&app, &cookie, &team, "First node", "sleep 2\n").await;
    let second = shell_template(&app, &cookie, &team, "Second node", "true\n").await;
    let (status, workflow, _) = call(
        &app,
        "POST",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Two node run",
            "description": "",
            "graph": {
                "nodes": [
                    {"id": "first", "template_id": first, "name": "first"},
                    {"id": "second", "template_id": second, "name": "second"}
                ],
                "edges": [{"from": "first", "to": "second", "when": "success"}]
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    let workflow_id = workflow["id"].as_str().expect("workflow id").to_string();
    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().expect("run id").to_string();
    let archive = download_backup(&app, &cookie).await;

    koreograf::arm_restore_enter_pause_for_test(&state);
    let _release = RestoreEnterPauseRelease(state.clone());
    let restore_app = app.clone();
    let restore_cookie = cookie.clone();
    let restore = tokio::spawn(async move {
        call_raw(
            &restore_app,
            "POST",
            "/api/v1/admin/backup",
            Some(&restore_cookie),
            &[("x-restore-confirm", "ERSETZEN")],
            Some(archive),
        )
        .await
    });
    let pause_state = state.clone();
    let paused = tokio::task::spawn_blocking(move || {
        koreograf::wait_restore_enter_paused_for_test(&pause_state)
    })
    .await
    .expect("pause wait");
    assert!(paused, "restore did not pause after entering maintenance");

    let mut first_done = false;
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        let (status, live, _) = call(
            &app,
            "GET",
            &format!("/api/workflow-jobs/{run_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{live}");
        assert_ne!(live["status"], "failed", "{live}");
        let first_phase = live["nodes"]
            .as_array()
            .and_then(|nodes| nodes.iter().find(|node| node["node_id"] == "first"))
            .map(|node| node["phase"].as_str().unwrap_or(""))
            .unwrap_or("");
        if first_phase == "successful" {
            first_done = true;
            break;
        }
    }
    assert!(first_done, "the first workflow node did not finish");
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    let (status, live, _) = call(
        &app,
        "GET",
        &format!("/api/workflow-jobs/{run_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{live}");
    assert_eq!(live["status"], "running", "{live}");
    let second_node = live["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|node| node["node_id"] == "second")
        .expect("second node");
    assert_ne!(second_node["phase"], "failed", "{live}");
    assert!(second_node["job_id"].is_null(), "{live}");

    drop(_release);
    let (status, refused, _) = restore.await.expect("restore task");
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "{}",
        String::from_utf8_lossy(&refused)
    );
    let refused: serde_json::Value = serde_json::from_slice(&refused).expect("error body");
    assert_eq!(refused["error"], "backup.still_running");
    let finished = wait_for_workflow(&app, &cookie, &team, &run_id).await;
    assert_eq!(finished["status"], "successful", "{finished}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "test-helpers")]
#[tokio::test(flavor = "multi_thread")]
async fn a_due_schedule_is_kept_during_a_refused_restore() {
    let harness = TestApp::boot("backup-restore-schedule", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let state = harness.state.clone();
    let (cookie, team) = login_admin(&app).await;
    let busy = shell_template(&app, &cookie, &team, "Busy job", "sleep 30\n").await;
    let scheduled = shell_template(&app, &cookie, &team, "Scheduled job", "echo scheduled\n").await;
    let (status, launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{busy}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");
    let busy_id = launched["id"].as_str().expect("job id").to_string();
    let tomorrow = (jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24))
        .strftime("%Y-%m-%d")
        .to_string();
    let (status, created, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{scheduled}/schedules"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Due now",
            "timezone": "UTC",
            "start_date": tomorrow,
            "start_time": "00:00",
            "frequency": "once",
            "end_kind": "never"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let schedule_id = created["id"].as_str().expect("schedule id").to_string();
    let yesterday = (jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24))
        .strftime("%Y-%m-%d")
        .to_string();
    let due_at = format!("{yesterday}T00:00:00Z");
    harness
        .execute_sql(&format!(
            "UPDATE schedules SET start_date = '{yesterday}', start_time = '00:00', \
             next_run_at = '{due_at}', occurrence_count = 0 WHERE id = '{schedule_id}'"
        ))
        .await;
    let archive = download_backup(&app, &cookie).await;

    koreograf::arm_restore_enter_pause_for_test(&state);
    let _release = RestoreEnterPauseRelease(state.clone());
    let restore_app = app.clone();
    let restore_cookie = cookie.clone();
    let restore = tokio::spawn(async move {
        call_raw(
            &restore_app,
            "POST",
            "/api/v1/admin/backup",
            Some(&restore_cookie),
            &[("x-restore-confirm", "ERSETZEN")],
            Some(archive),
        )
        .await
    });
    let pause_state = state.clone();
    let paused = tokio::task::spawn_blocking(move || {
        koreograf::wait_restore_enter_paused_for_test(&pause_state)
    })
    .await
    .expect("pause wait");
    assert!(paused, "restore did not pause after entering maintenance");

    koreograf::run_schedule_pass(&state)
        .await
        .expect("schedule pass");
    let (status, listed, _) = call(
        &app,
        "GET",
        &format!("/api/templates/{scheduled}/schedules"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let row = listed
        .as_array()
        .expect("schedules")
        .iter()
        .find(|item| item["id"] == schedule_id)
        .expect("schedule");
    assert_eq!(row["next_run_at"], due_at, "{listed}");
    assert!(row["missed_at"].is_null(), "{listed}");
    let (status, jobs, _) = call(&app, "GET", "/api/jobs", Some(&cookie), Some(&team), None).await;
    assert_eq!(status, StatusCode::OK, "{jobs}");
    assert!(scheduled_jobs(&jobs, &scheduled).is_empty(), "{jobs}");

    drop(_release);
    let (status, refused, _) = restore.await.expect("restore task");
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "{}",
        String::from_utf8_lossy(&refused)
    );
    let refused: serde_json::Value = serde_json::from_slice(&refused).expect("error body");
    assert_eq!(refused["error"], "backup.still_running");

    koreograf::run_schedule_pass(&state)
        .await
        .expect("schedule pass after restore");
    let (status, jobs, _) = call(&app, "GET", "/api/jobs", Some(&cookie), Some(&team), None).await;
    assert_eq!(status, StatusCode::OK, "{jobs}");
    let started = scheduled_jobs(&jobs, &scheduled);
    assert_eq!(started.len(), 1, "{jobs}");
    let job_id = started[0]["id"]
        .as_str()
        .expect("scheduled job")
        .to_string();
    let finished = wait_for_job(&app, &cookie, &team, &job_id).await;
    assert_eq!(finished["status"], "successful", "{finished}");
    let (status, canceled, _) = call(
        &app,
        "POST",
        &format!("/api/jobs/{busy_id}/cancel"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");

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
