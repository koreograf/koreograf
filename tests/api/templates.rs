use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use serde_json::json;

use crate::common::call_cookie as call;

use crate::common::*;

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_template_entry_path_is_rejected_and_marked_in_the_form() {
    let harness = TestApp::boot("entry", Options::default());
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
    let team = me["teams"][0]["id"].as_str().unwrap();

    let (status, ansible, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Empty playbook",
            "tool": "ansible",
            "entrypoint": "  ",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{ansible}");
    assert_eq!(ansible["error"], "ansible_needs_a_playbook_as_the_entry");

    let (status, tofu, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Empty module",
            "tool": "opentofu",
            "entrypoint": "",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{tofu}");
    assert_eq!(tofu["error"], "opentofu_needs_a_module_directory");

    let (status, outside, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Outside",
            "tool": "ansible",
            "entrypoint": "../secret",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{outside}");
    assert_eq!(outside["error"], "the_entry_path_must_be_relative_and_must");

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Site",
            "tool": "ansible",
            "entrypoint": "site.yml",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["entrypoint"], "site.yml");
    assert_eq!(created["fact_cache"], false);
    let id = created["id"].as_str().unwrap();
    let (status, fetched, _) = call(
        &app,
        "GET",
        &format!("/api/templates/{id}"),
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{fetched}");
    assert_eq!(fetched["fact_cache"], false);

    let (status, cached, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Cached site",
            "tool": "ansible",
            "entrypoint": "site.yml",
            "fact_cache": true,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{cached}");
    assert_eq!(cached["fact_cache"], true);
    let cached_id = cached["id"].as_str().unwrap();
    let (status, fetched, _) = call(
        &app,
        "GET",
        &format!("/api/templates/{cached_id}"),
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{fetched}");
    assert_eq!(fetched["fact_cache"], true);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_can_run_the_last_sync_offline() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = temp_dir("offline");
    let origin = temp_dir("offline-origin");
    let mut cfg = config(&dir, &Options::default());
    cfg.project_roots.push(origin.clone());
    let state = koreograf::boot(cfg).unwrap();
    let app = koreograf::router(state);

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
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    git(&origin, &["init", "-b", "main"]);
    git(&origin, &["config", "user.email", "test@example.com"]);
    git(&origin, &["config", "user.name", "Koreograf Test"]);
    std::fs::write(origin.join("marker.txt"), "synced\n").unwrap();
    git(&origin, &["add", "marker.txt"]);
    git(&origin, &["commit", "-m", "synced"]);
    let url = format!("file://{}", origin.display());

    let (status, project, _) = call(
        &app,
        "POST",
        "/api/projects",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Offline", "source_type": "git", "source": url})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().unwrap();
    let (status, synced, _) = call(
        &app,
        "POST",
        &format!("/api/projects/{project_id}/sync"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{synced}");

    std::fs::write(origin.join("marker.txt"), "newer\n").unwrap();
    git(&origin, &["add", "marker.txt"]);
    git(&origin, &["commit", "-m", "newer"]);

    let (status, defaults, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Default",
            "tool": "shell",
            "project_id": project_id,
            "spec": {"script": "echo ok"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{defaults}");
    assert_eq!(defaults["update_on_launch"], true);

    let (status, offline, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Keep",
            "tool": "shell",
            "project_id": project_id,
            "update_on_launch": false,
            "spec": {"script": "cat marker.txt"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{offline}");
    assert_eq!(offline["update_on_launch"], false);
    let offline_id = offline["id"].as_str().unwrap();
    let kept = launch_and_wait(&app, &cookie, &team, offline_id).await;
    assert_eq!(kept["status"], "successful", "{}", kept["events"]);
    assert_eq!(kept["parameters"]["update_on_launch"], false);
    assert_eq!(kept["parameters"]["project_name"], "Offline");
    let kept_id = kept["id"].as_str().unwrap().to_string();
    let kept_commit = kept["parameters"]["project_commit"]
        .as_str()
        .expect("project commit")
        .to_string();
    let kept_full = kept["parameters"]["project_commit_full"]
        .as_str()
        .expect("full project commit")
        .to_string();
    assert_eq!(kept_commit.chars().count(), 7);
    assert_eq!(kept_full.chars().count(), 40);
    assert!(kept_full.starts_with(&kept_commit));
    assert!(has_line(
        &kept,
        "system",
        "Using the checkout from the last sync."
    ));
    assert!(has_line(&kept, "stdout", "synced"));
    assert!(!has_line(&kept, "stdout", "newer"));

    let (status, fresh, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Fresh",
            "tool": "shell",
            "project_id": project_id,
            "update_on_launch": true,
            "spec": {"script": "cat marker.txt"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{fresh}");
    let fresh_id = fresh["id"].as_str().unwrap();
    let updated = launch_and_wait(&app, &cookie, &team, fresh_id).await;
    assert_eq!(updated["status"], "successful", "{}", updated["events"]);
    assert_eq!(updated["parameters"]["update_on_launch"], true);
    assert!(!has_line(
        &updated,
        "system",
        "Using the checkout from the last sync."
    ));
    assert!(has_line(&updated, "stdout", "newer"));
    let fresh_full = updated["parameters"]["project_commit_full"]
        .as_str()
        .expect("fresh full commit");
    assert_ne!(fresh_full, kept_full.as_str());

    let (status, synced_again, _) = call(
        &app,
        "POST",
        &format!("/api/projects/{project_id}/sync"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{synced_again}");
    let (status, old, _) = call(
        &app,
        "GET",
        &format!("/api/jobs/{kept_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{old}");
    assert_eq!(old["parameters"]["project_commit"], kept_commit);
    assert_eq!(old["parameters"]["project_commit_full"], kept_full);

    let missing = format!(
        "file://{}/koreograf-missing-{}",
        std::env::temp_dir().display(),
        nanos
    );
    let (status, absent, _) = call(
        &app,
        "POST",
        "/api/projects",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Absent", "source_type": "git", "source": missing})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{absent}");
    let absent_id = absent["id"].as_str().unwrap();
    let (status, blocked, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Blocked",
            "tool": "shell",
            "project_id": absent_id,
            "update_on_launch": false,
            "spec": {"script": "echo should-not-run"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{blocked}");
    let blocked_id = blocked["id"].as_str().unwrap();
    let failed = launch_and_wait(&app, &cookie, &team, blocked_id).await;
    assert_eq!(failed["status"], "failed", "{}", failed["events"]);
    assert!(has_line(&failed, "system", "Sync the Git project first."));
    assert!(!has_line(&failed, "stdout", "should-not-run"));

    let _ = std::fs::remove_dir_all(&origin);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn template_groups_are_team_scoped_and_only_operators_write() {
    let harness = TestApp::boot("template-groups", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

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
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, second, _) = call(
        &app,
        "POST",
        "/api/v1/teams",
        Some(&cookie),
        None,
        Some(json!({"name": "Second group team", "description": "Second"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let other_team = second["id"].as_str().unwrap().to_string();

    let (status, later, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Kubernetes", "position": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{later}");
    let later_id = later["id"].as_str().unwrap().to_string();

    let (status, first, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Patchday", "position": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let first_id = first["id"].as_str().unwrap().to_string();
    assert_eq!(first["team_id"], team);

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let names: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Patchday", "Kubernetes"]);

    let (status, renamed, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/template-groups/{later_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Cluster", "position": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["name"], "Cluster");
    assert_eq!(renamed["position"], 0);

    let (status, duplicate, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Cluster"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{duplicate}");
    assert_eq!(duplicate["error"], "that_name_is_already_used_in_this_team");

    let (status, other, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&other_team),
        Some(json!({"name": "Patchday"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other}");
    let other_group = other["id"].as_str().unwrap().to_string();

    let (status, cross_team, _) = call(
        &app,
        "POST",
        "/api/v1/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Cross team",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"},
            "group_id": other_group,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{cross_team}");
    assert_eq!(cross_team["error"], "template_group_is_missing");

    let (status, unknown, _) = call(
        &app,
        "POST",
        "/api/v1/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Unknown group",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"},
            "group_id": "missing-group",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{unknown}");
    assert_eq!(unknown["error"], "template_group_is_missing");

    let (status, viewer, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "group-viewer",
            "display_name": "Group Viewer",
            "password": "viewer-pass",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{viewer}");
    let (status, operator, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "group-operator",
            "display_name": "Group Operator",
            "password": "operator-pass",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{operator}");
    for (username, role) in [("group-viewer", "viewer"), ("group-operator", "operator")] {
        let (status, _, _) = call(
            &app,
            "POST",
            &format!("/api/teams/{team}/members"),
            Some(&cookie),
            Some(&team),
            Some(json!({"username": username, "role": role})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }
    let (_, _, viewer_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "group-viewer", "password": "viewer-pass"})),
    )
    .await;
    let viewer_cookie = viewer_cookie.expect("viewer cookie");
    let (_, _, operator_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "group-operator", "password": "operator-pass"})),
    )
    .await;
    let operator_cookie = operator_cookie.expect("operator cookie");

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/v1/template-groups",
        Some(&viewer_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed.as_array().unwrap().len(), 2);
    let (status, denied, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&viewer_cookie),
        Some(&team),
        Some(json!({"name": "Viewer group"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    let (status, _, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/template-groups/{first_id}"),
        Some(&viewer_cookie),
        Some(&team),
        Some(json!({"name": "Viewer rename"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call(
        &app,
        "PUT",
        "/api/v1/template-groups",
        Some(&viewer_cookie),
        Some(&team),
        Some(json!({"groups": [{"name": "Viewer batch"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/v1/template-groups/{first_id}"),
        Some(&viewer_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&operator_cookie),
        Some(&team),
        Some(json!({"name": "Operator group", "position": 2})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let operator_group = created["id"].as_str().unwrap().to_string();
    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/template-groups/{operator_group}"),
        Some(&operator_cookie),
        Some(&team),
        Some(json!({"name": "Operator renamed", "position": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["name"], "Operator renamed");
    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/v1/template-groups/{operator_group}"),
        Some(&operator_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/v1/template-groups/{other_group}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_group_save_swaps_names_and_rolls_back_a_duplicate() {
    let harness = TestApp::boot("template-group-swap", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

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
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, first, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Order 0", "position": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let first_id = first["id"].as_str().unwrap().to_string();
    let (status, second, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Order 1", "position": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let second_id = second["id"].as_str().unwrap().to_string();

    let (status, saved, _) = call(
        &app,
        "PUT",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"groups": [
            {"id": first_id, "name": "Order 1"},
            {"id": second_id, "name": "Order 0"},
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let names: Vec<&str> = saved
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Order 1", "Order 0"]);
    assert_eq!(saved[0]["position"], 0);
    assert_eq!(saved[1]["position"], 1);

    let (status, duplicate, _) = call(
        &app,
        "PUT",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"groups": [
            {"id": first_id, "name": "Same"},
            {"id": second_id, "name": "Same"},
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{duplicate}");
    assert_eq!(duplicate["error"], "that_name_is_already_used_in_this_team");

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let names: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Order 1", "Order 0"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_group_save_rejects_a_blank_name_and_keeps_the_rows() {
    let harness = TestApp::boot("template-group-blank", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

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
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, group, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Keep", "position": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    let group_id = group["id"].as_str().unwrap().to_string();

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/v1/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Affected shell",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"},
            "group_id": group_id,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let template_id = created["id"].as_str().unwrap().to_string();

    for (name, error) in [
        ("   ", "name_is_missing_or_too_long"),
        ("Keep\u{200b}", "the_name_has_invalid_characters"),
    ] {
        let (status, rejected, _) = call(
            &app,
            "PUT",
            "/api/v1/template-groups",
            Some(&cookie),
            Some(&team),
            Some(json!({"groups": [{"id": group_id, "name": name}]})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
        assert_eq!(rejected["error"], error);

        let (status, listed, _) = call(
            &app,
            "GET",
            "/api/v1/template-groups",
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{listed}");
        let groups = listed.as_array().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0]["id"], json!(group_id));
        assert_eq!(groups[0]["name"], "Keep");

        let (status, templates, _) = call(
            &app,
            "GET",
            "/api/v1/templates",
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{templates}");
        let stored = templates
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == template_id)
            .unwrap();
        assert_eq!(stored["group_id"], json!(group_id));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_group_save_replaces_a_deleted_name() {
    let harness = TestApp::boot("template-group-readd", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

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
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, old, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Order 4", "position": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{old}");
    let old_id = old["id"].as_str().unwrap().to_string();

    let (status, saved, _) = call(
        &app,
        "PUT",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"groups": [{"name": "Order 4"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let rows = saved.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "Order 4");
    assert_eq!(rows[0]["position"], 0);
    assert_ne!(rows[0]["id"], old_id);

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let listed = listed.as_array().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["name"], "Order 4");
    assert_ne!(listed[0]["id"], old_id);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_group_save_skips_a_group_deleted_elsewhere() {
    let harness = TestApp::boot("template-group-stale", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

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
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, vanished, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Vanished", "position": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{vanished}");
    let vanished_id = vanished["id"].as_str().unwrap().to_string();
    let (status, keep, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Keep", "position": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{keep}");
    let keep_id = keep["id"].as_str().unwrap().to_string();

    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/v1/template-groups/{vanished_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, saved, _) = call(
        &app,
        "PUT",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"groups": [
            {"id": vanished_id, "name": "Vanished"},
            {"id": keep_id, "name": "Keep"},
            {"name": "New"},
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let names: Vec<&str> = saved
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Keep", "New"]);

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let listed = listed.as_array().unwrap();
    assert_eq!(listed.len(), 2);
    assert!(!listed.iter().any(|item| item["id"] == vanished_id));
    assert!(listed.iter().any(|item| item["name"] == "New"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_keeps_its_group_until_the_field_replaces_it() {
    let harness = TestApp::boot("template-group-assign", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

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
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let mut group_ids = Vec::new();
    for (name, position) in [("Patchday", 0), ("Kubernetes", 1)] {
        let (status, group, _) = call(
            &app,
            "POST",
            "/api/v1/template-groups",
            Some(&cookie),
            Some(&team),
            Some(json!({"name": name, "position": position})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{group}");
        group_ids.push(group["id"].as_str().unwrap().to_string());
    }

    let body = json!({
        "name": "Grouped shell",
        "tool": "shell",
        "entrypoint": "",
        "spec": {"script": "true"},
        "group_id": group_ids[0],
    });
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/v1/templates",
        Some(&cookie),
        Some(&team),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let template_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["group_id"], json!(group_ids[0]));

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/v1/templates",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let stored = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == template_id)
        .unwrap();
    assert_eq!(stored["group_id"], json!(group_ids[0]));

    let mut update = body.clone();
    update["group_id"] = json!(group_ids[1]);
    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        Some(update),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["group_id"], json!(group_ids[1]));

    let mut keep = body.clone();
    keep.as_object_mut().unwrap().remove("group_id");
    let (status, kept, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        Some(keep),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["group_id"], json!(group_ids[1]));

    let mut clear = body.clone();
    clear["group_id"] = json!(null);
    let (status, cleared, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        Some(clear),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    assert!(cleared["group_id"].is_null());

    let mut assign = body.clone();
    assign["group_id"] = json!(group_ids[0]);
    let (status, assigned, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        Some(assign),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{assigned}");
    assert_eq!(assigned["group_id"], json!(group_ids[0]));

    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/v1/template-groups/{}", group_ids[0]),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, kept, _) = call(
        &app,
        "GET",
        &format!("/api/v1/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["name"], "Grouped shell");
    assert!(kept["group_id"].is_null());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_old_group_ids_field_is_rejected() {
    let harness = TestApp::boot("template-group-array", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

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
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, rejected, _) = call(
        &app,
        "POST",
        "/api/v1/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Old group field",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"},
            "group_ids": [],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_group_position_must_fit_the_stored_range() {
    let harness = TestApp::boot("template-group-position", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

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
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    for position in [4294967297i64, 2147483648, -1] {
        let (status, rejected, _) = call(
            &app,
            "POST",
            "/api/v1/template-groups",
            Some(&cookie),
            Some(&team),
            Some(json!({
                "name": format!("Out of range {position}"),
                "position": position,
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
        assert_eq!(rejected["error"], "position_is_out_of_range");
        assert_eq!(rejected["vars"]["min"], "0");
        assert_eq!(rejected["vars"]["max"], "2147483647");
    }

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert!(listed.as_array().unwrap().is_empty(), "{listed}");

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Small", "position": 7})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["position"], 7);
    let id = created["id"].as_str().unwrap().to_string();

    let (status, fetched, _) = call(
        &app,
        "GET",
        &format!("/api/v1/template-groups/{id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{fetched}");
    assert_eq!(fetched["position"], 7);

    let (status, moved, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/template-groups/{id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Small", "position": 9})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["position"], 9);

    let (status, rejected, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/template-groups/{id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Small", "position": 2147483648i64})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "position_is_out_of_range");

    let (status, fetched, _) = call(
        &app,
        "GET",
        &format!("/api/v1/template-groups/{id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{fetched}");
    assert_eq!(fetched["position"], 9);

    let (status, maxed, _) = call(
        &app,
        "POST",
        "/api/v1/template-groups",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Max", "position": 2147483647i64})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{maxed}");
    assert_eq!(maxed["position"], 2147483647i64);
    let maxed_id = maxed["id"].as_str().unwrap().to_string();

    let (status, fetched, _) = call(
        &app,
        "GET",
        &format!("/api/v1/template-groups/{maxed_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{fetched}");
    assert_eq!(fetched["position"], 2147483647i64);
    let _ = std::fs::remove_dir_all(&dir);
}

async fn templates_and_workflows_in_use_are_refused(harness: &TestApp) {
    let app = harness.app.clone();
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
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Shared template",
            "tool": "ansible",
            "entrypoint": "site.yml"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();

    let (status, workflow, _) = call(
        &app,
        "POST",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Uses shared template",
            "description": "",
            "graph": {
                "nodes": [
                    {"id": "one", "template_id": template_id, "name": "one"}
                ],
                "edges": []
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    let workflow_id = workflow["id"].as_str().unwrap().to_string();

    let (status, template_hook, _) = call(
        &app,
        "POST",
        "/api/hooks",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Template hook",
            "match_alertname": "DiskSpaceLow",
            "template_id": template_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template_hook}");
    let template_hook_id = template_hook["id"].as_str().unwrap().to_string();

    let (status, workflow_hook, _) = call(
        &app,
        "POST",
        "/api/hooks",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Workflow hook",
            "match_alertname": "DiskSpaceLow",
            "workflow_id": workflow_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow_hook}");
    let workflow_hook_id = workflow_hook["id"].as_str().unwrap().to_string();

    let (status, refused, _) = call(
        &app,
        "DELETE",
        &format!("/api/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "template_is_in_use");
    let names = refused["vars"]["names"].as_str().unwrap_or("");
    assert!(names.contains("Uses shared template"), "{names}");
    assert!(names.contains("Template hook"), "{names}");
    assert!(!names.contains("Workflow hook"), "{names}");

    let (status, refused, _) = call(
        &app,
        "DELETE",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "workflow_is_in_use");
    assert_eq!(refused["vars"]["names"], "Workflow hook");

    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/hooks/{template_hook_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, refused, _) = call(
        &app,
        "DELETE",
        &format!("/api/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["vars"]["names"], "Uses shared template");

    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/hooks/{workflow_hook_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_or_workflow_in_use_cannot_be_deleted() {
    let harness = TestApp::boot("delete-in-use", Options::default());
    templates_and_workflows_in_use_are_refused(&harness).await;
    drop(harness);
    if let Some(harness) = TestApp::boot_postgres("delete-in-use-pg", Options::default()).await {
        templates_and_workflows_in_use_are_refused(&harness).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_launch_and_prompt_fields_are_named() {
    let harness = TestApp::boot("unknown-launch-field", Options::default());
    let app = harness.app.clone();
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
    let team = me["teams"][0]["id"].as_str().unwrap();

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/v1/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Unknown fields",
            "tool": "ansible",
            "entrypoint": "site.yml",
            "no_environment": true,
            "prompt_on_launch": true,
            "spec": {"job_type": "run"},
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap();

    let (status, rejected, _) = call(
        &app,
        "POST",
        &format!("/api/v1/templates/{id}/launch"),
        Some(&cookie),
        Some(team),
        Some(json!({"spec": {"job_tags": "x"}})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "unknown_launch_field");
    assert_eq!(rejected["vars"]["field"], "job_tags");

    let known = json!({
        "name": "Unknown fields",
        "tool": "ansible",
        "entrypoint": "site.yml",
        "no_environment": true,
        "prompt_on_launch": true,
        "prompt_fields": ["limit"],
        "spec": {"job_type": "run"},
    });
    let (status, saved, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/templates/{id}"),
        Some(&cookie),
        Some(team),
        Some(known.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["prompt_fields"], json!(["limit"]));

    let mut unknown = known;
    unknown["prompt_fields"] = json!(["job_tags"]);
    let (status, rejected, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/templates/{id}"),
        Some(&cookie),
        Some(team),
        Some(unknown),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "unknown_prompt_field");
    assert_eq!(rejected["vars"]["field"], "job_tags");
}
