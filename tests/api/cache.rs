use std::path::Path;

use axum::http::StatusCode;
use serde_json::{json, Value};

use crate::common::call_cookie as call;

use crate::common::*;

fn seed_dirs(dir: &Path, team: &str) -> std::path::PathBuf {
    let root = dir.join("cache").join(team);
    std::fs::create_dir_all(root.join("collections/ansible_collections/acme/tools")).unwrap();
    std::fs::write(
        root.join("collections/ansible_collections/acme/tools/MANIFEST.json"),
        br#"{"collection_info":{"version":"1.2.3"}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("roles/common")).unwrap();
    std::fs::write(root.join("roles/common/.koreograf_commit"), b"abc1234\n").unwrap();
    std::fs::create_dir_all(root.join("collections/sets/set-b/ansible_collections/acme/tools"))
        .unwrap();
    std::fs::write(
        root.join("collections/sets/set-b/ansible_collections/acme/tools/MANIFEST.json"),
        br#"{"collection_info":{"version":"2.0.0"}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("roles/sets/set-b/demo/meta")).unwrap();
    std::fs::write(
        root.join("roles/sets/set-b/demo/meta/.galaxy_install_info"),
        br#"{"version": "2.0.0"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("tofu/registry.example.com")).unwrap();
    std::fs::write(root.join("tofu/registry.example.com/provider"), [0_u8; 8]).unwrap();
    let provider = root.join("tofu/registry.opentofu.org/hashicorp/null/3.2.1/linux_amd64");
    std::fs::create_dir_all(&provider).unwrap();
    std::fs::write(provider.join("provider"), [0_u8; 16]).unwrap();
    std::fs::create_dir_all(root.join("tofu-state/tpl-1")).unwrap();
    std::fs::write(root.join("tofu-state/tpl-1/state.json"), b"{}").unwrap();
    std::fs::write(root.join("unknown-entry.txt"), b"keep").unwrap();
    root
}

fn assert_cleared(root: &Path) {
    assert!(!root.join("collections").exists(), "collections stayed");
    assert!(!root.join("roles").exists(), "roles stayed");
    assert!(
        !root.join("collections/sets").exists(),
        "collection sets stayed"
    );
    assert!(!root.join("roles/sets").exists(), "role sets stayed");
    assert!(!root.join("tofu").exists(), "tofu stayed");
    assert!(
        root.join("tofu-state/tpl-1/state.json").exists(),
        "OpenTofu state was removed"
    );
    assert!(
        root.join("unknown-entry.txt").exists(),
        "an unknown entry was removed"
    );
}

async fn create_member(
    app: &axum::Router,
    admin: &str,
    admin_team: &str,
    member_team: &str,
    username: &str,
    role: &str,
) -> String {
    let (status, created, _) = call(
        app,
        "POST",
        "/api/users",
        Some(admin),
        Some(admin_team),
        Some(json!({
            "username": username,
            "display_name": username,
            "password": format!("{username}-pass"),
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (status, member, _) = call(
        app,
        "POST",
        &format!("/api/teams/{member_team}/members"),
        Some(admin),
        Some(admin_team),
        Some(json!({"username": username, "role": role})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{member}");
    let (status, _, cookie) = call(
        app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": username, "password": format!("{username}-pass")})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    cookie.expect("member cookie")
}

async fn activity(app: &axum::Router, cookie: &str, team: &str) -> Value {
    let (status, body, _) = call(
        app,
        "GET",
        "/api/v1/activity?object_type=cache",
        Some(cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn cache_entries(app: &axum::Router, cookie: &str, team: &str) -> Value {
    for _ in 0..100 {
        let (status, body, _) = call(
            app,
            "GET",
            "/api/v1/cache/entries",
            Some(cookie),
            Some(team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if body["refreshing"] == false {
            return body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the cache details did not finish refreshing");
}

fn entry<'a>(body: &'a Value, path: &str) -> &'a Value {
    body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["path"] == path)
        .unwrap_or_else(|| panic!("missing cache entry {path}: {body}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn cache_report_lists_legacy_and_set_entries() {
    let harness = TestApp::boot("cache-sets-report", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let root = seed_dirs(&dir, &team);

    let (status, report, _) = call(
        &app,
        "GET",
        "/api/v1/cache",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(
        report["collections"],
        json!([
            {"name": "acme.tools", "version": "1.2.3"},
            {"name": "acme.tools", "version": "2.0.0"}
        ]),
        "{report}"
    );
    assert_eq!(
        report["roles"],
        json!([
            {"name": "common", "version": ""},
            {"name": "demo", "version": "2.0.0"}
        ]),
        "{report}"
    );
    assert!(root.join("collections/sets/set-b").is_dir());
    assert!(root.join("roles/sets/set-b").is_dir());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_clears_only_the_disposable_cache_and_records_activity() {
    let harness = TestApp::boot("cache-owner", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let root = seed_dirs(&dir, &team);
    let outside = dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keep.txt"), b"keep").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("roles/outside-link")).unwrap();
    }

    let (status, cleared, _) = call(
        &app,
        "DELETE",
        "/api/v1/cache",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{cleared}");
    assert_cleared(&root);
    assert!(outside.join("keep.txt").exists(), "a symlink was followed");

    let (status, report, _) = call(
        &app,
        "GET",
        "/api/v1/cache",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["collections"], json!([]));
    assert_eq!(report["roles"], json!([]));
    assert_eq!(report["collections_bytes"], 0);
    assert_eq!(report["roles_bytes"], 0);
    assert_eq!(report["tofu_bytes"], 0);
    assert_eq!(
        report["note"],
        "the_cache_holds_dependencies_and_keeps_the_opentofu_state"
    );

    let rows = activity(&app, &cookie, &team).await;
    assert_eq!(rows["total"], 1, "{rows}");
    let item = &rows["items"][0];
    assert_eq!(item["action"], "delete");
    assert_eq!(item["object_type"], "cache");
    assert_eq!(item["result"], "success");
    assert_eq!(item["actor"], "admin");
    assert_eq!(item["team_id"], team);

    let (status, again, _) = call(
        &app,
        "DELETE",
        "/api/v1/cache",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{again}");
    assert_eq!(activity(&app, &cookie, &team).await["total"], 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn viewers_and_operators_cannot_clear_the_cache() {
    let harness = TestApp::boot("cache-roles", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let root = seed_dirs(&dir, &team);
    let viewer = create_member(&app, &cookie, &team, &team, "cache-viewer", "viewer").await;
    let operator = create_member(&app, &cookie, &team, &team, "cache-operator", "operator").await;

    for member in [&viewer, &operator] {
        let (status, denied, _) = call(
            &app,
            "DELETE",
            "/api/v1/cache",
            Some(member),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
        assert!(root.join("collections").exists());
        assert!(root.join("roles").exists());
        assert!(root.join("tofu").exists());
    }
    assert_eq!(activity(&app, &cookie, &team).await["total"], 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_owner_of_another_team_cannot_clear_this_cache() {
    let harness = TestApp::boot("cache-foreign-owner", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let root = seed_dirs(&dir, &team);

    let (status, other, _) = call(
        &app,
        "POST",
        "/api/teams",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Cache other", "description": ""})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other}");
    let other_team = other["id"].as_str().unwrap();
    let owner = create_member(
        &app,
        &cookie,
        &team,
        other_team,
        "cache-other-owner",
        "owner",
    )
    .await;

    let (status, denied, _) = call(
        &app,
        "DELETE",
        "/api/v1/cache",
        Some(&owner),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert!(root.join("collections").exists());
    assert_eq!(activity(&app, &cookie, &team).await["total"], 0);

    let (status, allowed, _) = call(
        &app,
        "DELETE",
        "/api/v1/cache",
        Some(&owner),
        Some(other_team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{allowed}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pending_job_blocks_the_clear_until_it_finishes() {
    let harness = TestApp::boot("cache-busy", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let root = seed_dirs(&dir, &team);
    let (status, template, _) = call(
        &app,
        "POST",
        "/api/v1/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Cache busy",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "#!/bin/sh\nsleep 10\n"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap();
    let (status, job, _) = call(
        &app,
        "POST",
        &format!("/api/v1/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{job}");
    let job_id = job["id"].as_str().unwrap();

    let (status, refused, _) = call(
        &app,
        "DELETE",
        "/api/v1/cache",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "a_job_is_running");
    assert!(root.join("collections").exists());
    assert!(root.join("roles").exists());
    assert!(root.join("tofu").exists());
    assert_eq!(activity(&app, &cookie, &team).await["total"], 0);

    let (status, canceled, _) = call(
        &app,
        "POST",
        &format!("/api/v1/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    let finished = wait_for_job(&app, &cookie, &team, job_id).await;
    assert_eq!(finished["status"], "canceled");

    let (status, cleared, _) = call(
        &app,
        "DELETE",
        "/api/v1/cache",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{cleared}");
    assert_cleared(&root);
    assert_eq!(activity(&app, &cookie, &team).await["total"], 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pending_job_blocks_a_single_cache_delete_until_it_finishes() {
    let harness = TestApp::boot("cache-single-busy", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let root = seed_dirs(&dir, &team);
    let (status, template, _) = call(
        &app,
        "POST",
        "/api/v1/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Single cache busy",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "#!/bin/sh\nsleep 10\n"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap();
    let (status, job, _) = call(
        &app,
        "POST",
        &format!("/api/v1/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{job}");
    let job_id = job["id"].as_str().unwrap();
    let path = "collections/ansible_collections/acme/tools";
    let (status, refused, _) = call(
        &app,
        "DELETE",
        &format!("/api/v1/cache/entries/{path}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "a_job_is_running");
    assert!(root.join(path).exists());
    assert_eq!(activity(&app, &cookie, &team).await["total"], 0);

    let (status, canceled, _) = call(
        &app,
        "POST",
        &format!("/api/v1/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    let finished = wait_for_job(&app, &cookie, &team, job_id).await;
    assert_eq!(finished["status"], "canceled");

    let (status, removed, _) = call(
        &app,
        "DELETE",
        &format!("/api/v1/cache/entries/{path}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{removed}");
    assert!(!root.join(path).exists());
    assert!(root
        .join("collections/sets/set-b/ansible_collections/acme/tools")
        .exists());
    assert!(root.join("tofu-state/tpl-1/state.json").exists());
    let rows = activity(&app, &cookie, &team).await;
    assert_eq!(rows["total"], 1, "{rows}");
    assert_eq!(rows["items"][0]["action"], "delete");
    assert_eq!(rows["items"][0]["object_name"], path);
    assert_eq!(rows["items"][0]["result"], "success");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_cache_request_waits_for_the_full_report() {
    let harness = TestApp::boot("cache-first", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let root = dir.join("cache").join(&team);
    let files = root.join("collections/ansible_collections/acme/tools/files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(
        root.join("collections/ansible_collections/acme/tools/MANIFEST.json"),
        br#"{"collection_info":{"version":"1.2.3"}}"#,
    )
    .unwrap();
    for index in 0..25_000 {
        std::fs::write(files.join(format!("file-{index}")), b"x").unwrap();
    }

    let (status, report, _) = call(
        &app,
        "GET",
        "/api/v1/cache",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{report}");
    assert!(
        report["collections_bytes"].as_u64().unwrap() >= 25_000,
        "{report}"
    );
    assert!(
        report["collections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "acme.tools"),
        "{report}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn cache_entries_list_details_and_owner_deletes_one_entry() {
    let harness = TestApp::boot("cache-details", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let root = seed_dirs(&dir, &team);

    let details = cache_entries(&app, &cookie, &team).await;
    assert_eq!(
        details["note"],
        "the_cache_holds_dependencies_and_keeps_the_opentofu_state"
    );
    let flat = entry(&details, "collections/ansible_collections/acme/tools");
    assert_eq!(flat["kind"], "collection");
    assert_eq!(flat["name"], "acme.tools");
    assert_eq!(flat["version"], "1.2.3");
    assert_eq!(flat["commit"], "");
    assert!(flat["size"].as_u64().unwrap() > 0);
    assert!(flat["modified_at"].as_str().unwrap().ends_with('Z'));
    let set = entry(
        &details,
        "collections/sets/set-b/ansible_collections/acme/tools",
    );
    assert_eq!(set["version"], "2.0.0");
    let common = entry(&details, "roles/common");
    assert_eq!(common["kind"], "role");
    assert_eq!(common["version"], "");
    assert_eq!(common["commit"], "abc1234");
    let demo = entry(&details, "roles/sets/set-b/demo");
    assert_eq!(demo["version"], "2.0.0");
    let provider = entry(&details, "tofu/registry.opentofu.org/hashicorp/null/3.2.1");
    assert_eq!(provider["kind"], "provider");
    assert_eq!(provider["name"], "registry.opentofu.org/hashicorp/null");
    assert_eq!(provider["version"], "3.2.1");
    assert_eq!(provider["size"], 16);

    let (status, removed, _) = call(
        &app,
        "DELETE",
        "/api/v1/cache/entries/collections/ansible_collections/acme/tools",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{removed}");
    assert!(!root
        .join("collections/ansible_collections/acme/tools")
        .exists());
    assert!(root
        .join("collections/sets/set-b/ansible_collections/acme/tools")
        .exists());
    assert!(root.join("roles/common").exists());
    assert!(root.join("tofu").exists());
    assert!(root.join("tofu-state/tpl-1/state.json").exists());
    assert!(root.join("unknown-entry.txt").exists());

    let rows = activity(&app, &cookie, &team).await;
    assert_eq!(rows["total"], 1, "{rows}");
    let item = &rows["items"][0];
    assert_eq!(item["action"], "delete");
    assert_eq!(item["object_type"], "cache");
    assert_eq!(
        item["object_name"],
        "collections/ansible_collections/acme/tools"
    );
    assert_eq!(item["result"], "success");
    assert_eq!(item["actor"], "admin");

    let details = cache_entries(&app, &cookie, &team).await;
    assert!(details["entries"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["path"] != "collections/ansible_collections/acme/tools"));
    assert!(details["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| { item["path"] == "collections/sets/set-b/ansible_collections/acme/tools" }));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn cache_entries_and_single_delete_need_the_owner_role() {
    let harness = TestApp::boot("cache-details-roles", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let root = seed_dirs(&dir, &team);
    let viewer = create_member(&app, &cookie, &team, &team, "detail-viewer", "viewer").await;
    let operator = create_member(&app, &cookie, &team, &team, "detail-operator", "operator").await;

    for member in [&viewer, &operator] {
        let (status, denied, _) = call(
            &app,
            "GET",
            "/api/v1/cache/entries",
            Some(member),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
        let (status, denied, _) = call(
            &app,
            "DELETE",
            "/api/v1/cache/entries/collections/ansible_collections/acme/tools",
            Some(member),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
        assert!(root
            .join("collections/ansible_collections/acme/tools")
            .exists());
    }

    let (status, other, _) = call(
        &app,
        "POST",
        "/api/v1/teams",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Cache details other", "description": ""})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other}");
    let other_team = other["id"].as_str().unwrap();
    let foreign = create_member(
        &app,
        &cookie,
        &team,
        other_team,
        "detail-foreign-owner",
        "owner",
    )
    .await;
    let (status, denied, _) = call(
        &app,
        "GET",
        "/api/v1/cache/entries",
        Some(&foreign),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    let (status, denied, _) = call(
        &app,
        "DELETE",
        "/api/v1/cache/entries/collections/ansible_collections/acme/tools",
        Some(&foreign),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert!(root
        .join("collections/ansible_collections/acme/tools")
        .exists());
    assert_eq!(activity(&app, &cookie, &team).await["total"], 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn single_cache_delete_rejects_unsafe_names_and_symlinks() {
    let harness = TestApp::boot("cache-details-unsafe", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let root = seed_dirs(&dir, &team);
    let outside = dir.join("outside-details");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keep.txt"), b"keep").unwrap();
    let mut paths = vec![
        "roles/../../outside-details",
        "../outside-details",
        "roles/common/../../../outside-details",
        "/etc/passwd",
        "%2Fetc%2Fpasswd",
        "collections%2Fansible_collections%2Facme%2Ftools",
        "roles/common/",
    ];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("roles/outside-link")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("tofu/linkhost")).unwrap();
        paths.extend(["roles/outside-link", "tofu/linkhost/ns/type/1.0"]);
    }
    for path in paths {
        let uri = format!("/api/v1/cache/entries/{path}");
        let (status, denied, _) =
            call(&app, "DELETE", &uri, Some(&cookie), Some(&team), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {denied}");
        assert_eq!(denied["error"], "invalid_cache_entry", "{path}: {denied}");
    }
    assert!(outside.join("keep.txt").exists());
    assert!(root
        .join("collections/ansible_collections/acme/tools")
        .exists());
    assert!(root.join("roles/common").exists());
    assert!(root.join("roles/sets/set-b/demo").exists());
    assert!(root
        .join("tofu/registry.opentofu.org/hashicorp/null/3.2.1")
        .exists());
    assert_eq!(activity(&app, &cookie, &team).await["total"], 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn cache_details_return_fast_and_load_entries_in_the_background() {
    let harness = TestApp::boot("cache-details-fast", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let root = dir.join("cache").join(&team);
    let files = root.join("collections/ansible_collections/acme/tools/files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(
        root.join("collections/ansible_collections/acme/tools/MANIFEST.json"),
        br#"{"collection_info":{"version":"1.2.3"}}"#,
    )
    .unwrap();
    for index in 0..25_000 {
        std::fs::write(files.join(format!("file-{index}")), b"x").unwrap();
    }

    let started = std::time::Instant::now();
    let (status, first, _) = call(
        &app,
        "GET",
        "/api/v1/cache/entries",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    let elapsed = started.elapsed();
    assert_eq!(status, StatusCode::OK, "{first}");
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "the cache details waited {elapsed:?} for the directory walk"
    );
    let details = cache_entries(&app, &cookie, &team).await;
    let acme = entry(&details, "collections/ansible_collections/acme/tools");
    assert!(acme["size"].as_u64().unwrap() >= 25_000);
    assert_eq!(acme["version"], "1.2.3");
    let _ = std::fs::remove_dir_all(&dir);
}
