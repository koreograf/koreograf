use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::json;

use crate::common::*;

const POLLS: usize = 200;
const POLL_STEP: Duration = Duration::from_millis(50);

fn git_identity(origin: &Path) {
    git(origin, &["init", "-b", "main"]);
    git(origin, &["config", "user.email", "test@example.com"]);
    git(origin, &["config", "user.name", "Koreograf Test"]);
}

fn commit_pair(origin: &Path, label: &str) {
    std::fs::write(origin.join("left.txt"), format!("{label}\n")).unwrap();
    std::fs::write(origin.join("right.txt"), format!("{label}\n")).unwrap();
    git(origin, &["add", "left.txt", "right.txt"]);
    git(origin, &["commit", "-m", label]);
}

fn boot_with_origins(label: &str, origins: &[&Path]) -> TestApp {
    let mut options = Options {
        max_concurrent_jobs: 4,
        max_concurrent_jobs_per_team: 4,
        ..Options::default()
    };
    for origin in origins {
        options.project_roots.push(origin.to_path_buf());
    }
    TestApp::boot(label, options)
}

async fn signed_in(app: &TestApp) -> (String, String) {
    let (status, me, cookie) = call_cookie(
        &app.app,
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

async fn create_git_project(
    app: &TestApp,
    cookie: &str,
    team: &str,
    name: &str,
    origin: &Path,
) -> String {
    let url = format!("file://{}", origin.display());
    let (status, project) = app
        .call(
            "POST",
            "/api/projects",
            Some(cookie),
            Some(team),
            Some(json!({"name": name, "source_type": "git", "source": url})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    project["id"].as_str().unwrap().to_string()
}

async fn sync_project(app: &TestApp, cookie: &str, team: &str, project_id: &str) {
    let (status, body) = app
        .call(
            "POST",
            &format!("/api/projects/{project_id}/sync"),
            Some(cookie),
            Some(team),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn shell_template(
    app: &TestApp,
    cookie: &str,
    team: &str,
    name: &str,
    project_id: &str,
    update_on_launch: bool,
) -> String {
    let (status, template) = app
        .call(
            "POST",
            "/api/templates",
            Some(cookie),
            Some(team),
            Some(json!({
                "name": name,
                "tool": "shell",
                "project_id": project_id,
                "update_on_launch": update_on_launch,
                "spec": {"script": "cat left.txt; cat right.txt"}
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    template["id"].as_str().unwrap().to_string()
}

async fn launch(app: &TestApp, cookie: &str, team: &str, template_id: &str) -> String {
    let (status, job) = app
        .call(
            "POST",
            &format!("/api/templates/{template_id}/launch"),
            Some(cookie),
            Some(team),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{job}");
    job["id"].as_str().unwrap().to_string()
}

async fn job_body(app: &TestApp, cookie: &str, team: &str, job_id: &str) -> serde_json::Value {
    let (status, body) = app
        .call(
            "GET",
            &format!("/api/jobs/{job_id}"),
            Some(cookie),
            Some(team),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn wait_until_finished(
    app: &TestApp,
    cookie: &str,
    team: &str,
    job_id: &str,
) -> serde_json::Value {
    for _ in 0..POLLS {
        let body = job_body(app, cookie, team, job_id).await;
        if matches!(
            body["status"].as_str(),
            Some("successful" | "failed" | "canceled")
        ) {
            return body;
        }
        tokio::time::sleep(POLL_STEP).await;
    }
    panic!("job {job_id} did not finish");
}

async fn wait_for_file(path: &Path) {
    for _ in 0..POLLS {
        if path.is_file() {
            return;
        }
        tokio::time::sleep(POLL_STEP).await;
    }
    panic!("{} did not appear", path.display());
}

fn copied_pair(data_dir: &Path, job_id: &str) -> (String, String) {
    let root = data_dir.join("jobs").join(job_id).join("project");
    let left = std::fs::read_to_string(root.join("left.txt")).unwrap();
    let right = std::fs::read_to_string(root.join("right.txt")).unwrap();
    (left, right)
}

fn assert_one_commit(data_dir: &Path, job_id: &str, allowed: &[&str]) {
    let (left, right) = copied_pair(data_dir, job_id);
    assert_eq!(left, right, "job {job_id} copied a mixed tree");
    let label = left.trim();
    assert!(
        allowed.contains(&label),
        "job {job_id} copied {label:?}, expected one of {allowed:?}"
    );
}

fn install_wait_hook(checkout: &Path, gate: &Path) {
    std::fs::create_dir_all(gate).unwrap();
    let started = gate.join("started");
    let release = gate.join("release");
    let hook = checkout.join(".git").join("hooks").join("post-merge");
    let script = format!(
        "#!/bin/sh\ntouch '{}'\nwhile [ ! -f '{}' ]; do sleep 0.05; done\n",
        started.display(),
        release.display()
    );
    std::fs::write(&hook, script).unwrap();
    let mut permissions = std::fs::metadata(&hook).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&hook, permissions).unwrap();
}

fn checkout_dir(data_dir: &Path, project_id: &str) -> PathBuf {
    data_dir.join("checkouts").join(project_id)
}

fn release_gate(gate: &Path) {
    std::fs::write(gate.join("release"), "go\n").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn two_jobs_of_one_project_each_copy_one_commit() {
    let origin = temp_dir("checkout-origin");
    git_identity(&origin);
    commit_pair(&origin, "one");
    let app = boot_with_origins("checkout-two-jobs", &[&origin]);
    let (cookie, team) = signed_in(&app).await;
    let project_id = create_git_project(&app, &cookie, &team, "Shared", &origin).await;
    sync_project(&app, &cookie, &team, &project_id).await;
    let template_id = shell_template(&app, &cookie, &team, "Shared run", &project_id, true).await;

    commit_pair(&origin, "two");
    let first = launch(&app, &cookie, &team, &template_id).await;
    let second = launch(&app, &cookie, &team, &template_id).await;
    let first_done = wait_until_finished(&app, &cookie, &team, &first).await;
    let second_done = wait_until_finished(&app, &cookie, &team, &second).await;
    assert_eq!(first_done["status"], "successful", "{first_done}");
    assert_eq!(second_done["status"], "successful", "{second_done}");
    assert_one_commit(&app.dir, &first, &["one", "two"]);
    assert_one_commit(&app.dir, &second, &["one", "two"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sync_waits_while_a_job_holds_the_checkout() {
    let origin = temp_dir("checkout-sync-origin");
    git_identity(&origin);
    commit_pair(&origin, "one");
    let app = boot_with_origins("checkout-sync-job", &[&origin]);
    let (cookie, team) = signed_in(&app).await;
    let project_id = create_git_project(&app, &cookie, &team, "Locked", &origin).await;
    sync_project(&app, &cookie, &team, &project_id).await;
    let template_id = shell_template(&app, &cookie, &team, "Locked run", &project_id, true).await;

    let gate = temp_dir("checkout-sync-gate");
    install_wait_hook(&checkout_dir(&app.dir, &project_id), &gate);
    commit_pair(&origin, "two");
    let job_id = launch(&app, &cookie, &team, &template_id).await;
    wait_for_file(&gate.join("started")).await;

    let sync_app = app.app.clone();
    let sync_cookie = cookie.clone();
    let sync_team = team.clone();
    let sync_project_id = project_id.clone();
    let sync = tokio::spawn(async move {
        call(
            &sync_app,
            "POST",
            &format!("/api/projects/{sync_project_id}/sync"),
            Some(&sync_cookie),
            Some(&sync_team),
            Some(json!({})),
        )
        .await
    });

    let stage = app.dir.join("jobs").join(&job_id).join("project");
    for _ in 0..20 {
        assert!(
            !stage.join("left.txt").is_file(),
            "the job copied the tree while git was still updating the checkout"
        );
        assert!(
            !sync.is_finished(),
            "sync finished while the job still held the checkout"
        );
        tokio::time::sleep(POLL_STEP).await;
    }

    release_gate(&gate);
    let job = wait_until_finished(&app, &cookie, &team, &job_id).await;
    assert_eq!(job["status"], "successful", "{job}");
    let (status, body) = sync.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_one_commit(&app.dir, &job_id, &["two"]);
    let checkout = checkout_dir(&app.dir, &project_id);
    assert_eq!(
        std::fs::read_to_string(checkout.join("left.txt")).unwrap(),
        std::fs::read_to_string(checkout.join("right.txt")).unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn jobs_of_two_projects_update_their_checkouts_together() {
    let origin_a = temp_dir("checkout-origin-a");
    let origin_b = temp_dir("checkout-origin-b");
    git_identity(&origin_a);
    git_identity(&origin_b);
    commit_pair(&origin_a, "alpha");
    commit_pair(&origin_b, "beta");
    let app = boot_with_origins("checkout-two-projects", &[&origin_a, &origin_b]);
    let (cookie, team) = signed_in(&app).await;
    let project_a = create_git_project(&app, &cookie, &team, "Alpha", &origin_a).await;
    let project_b = create_git_project(&app, &cookie, &team, "Beta", &origin_b).await;
    sync_project(&app, &cookie, &team, &project_a).await;
    sync_project(&app, &cookie, &team, &project_b).await;
    let template_a = shell_template(&app, &cookie, &team, "Alpha run", &project_a, true).await;
    let template_b = shell_template(&app, &cookie, &team, "Beta run", &project_b, true).await;

    let gate = temp_dir("checkout-parallel-gate");
    install_wait_hook(&checkout_dir(&app.dir, &project_a), &gate);
    commit_pair(&origin_a, "alpha-2");
    commit_pair(&origin_b, "beta-2");
    let job_a = launch(&app, &cookie, &team, &template_a).await;
    wait_for_file(&gate.join("started")).await;
    let job_b = launch(&app, &cookie, &team, &template_b).await;
    let done_b = wait_until_finished(&app, &cookie, &team, &job_b).await;
    assert_eq!(done_b["status"], "successful", "{done_b}");
    assert!(
        !job_body(&app, &cookie, &team, &job_a).await["status"]
            .as_str()
            .is_some_and(|status| matches!(status, "successful" | "failed" | "canceled")),
        "the blocked project finished before its checkout lock was released"
    );
    assert_one_commit(&app.dir, &job_b, &["beta-2"]);

    release_gate(&gate);
    let done_a = wait_until_finished(&app, &cookie, &team, &job_a).await;
    assert_eq!(done_a["status"], "successful", "{done_a}");
    assert_one_commit(&app.dir, &job_a, &["alpha-2"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_sync_releases_the_checkout_lock() {
    let origin = temp_dir("checkout-recover-origin");
    git_identity(&origin);
    commit_pair(&origin, "ready");
    let app = boot_with_origins("checkout-lock-error", &[&origin]);
    let (cookie, team) = signed_in(&app).await;
    let missing = origin.join("missing");
    let (status, project) = app
        .call(
            "POST",
            "/api/projects",
            Some(&cookie),
            Some(&team),
            Some(json!({
                "name": "Recover",
                "source_type": "git",
                "source": format!("file://{}", missing.display())
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().unwrap().to_string();
    let (status, failed) = app
        .call(
            "POST",
            &format!("/api/projects/{project_id}/sync"),
            Some(&cookie),
            Some(&team),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{failed}");

    let (status, updated) = app
        .call(
            "PUT",
            &format!("/api/projects/{project_id}"),
            Some(&cookie),
            Some(&team),
            Some(json!({"source": format!("file://{}", origin.display())})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["sync"]["ok"], true, "{updated}");

    let template_id = shell_template(&app, &cookie, &team, "Recover run", &project_id, true).await;
    let job_id = launch(&app, &cookie, &team, &template_id).await;
    let job = wait_until_finished(&app, &cookie, &team, &job_id).await;
    assert_eq!(job["status"], "successful", "{job}");
    assert_one_commit(&app.dir, &job_id, &["ready"]);
}
