use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use koreograf::{LocalJobs, RunnerMode};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::common::{call_bearer_team as call_bearer, call_cookie as call};

use crate::common::*;

#[tokio::test(flavor = "multi_thread")]
async fn responses_carry_standard_headers() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-headers-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let state = koreograf::boot(config(&dir, &Options::default())).unwrap();
    assert!(!state.cfg.hsts);
    let app = koreograf::router(state);
    for path in ["/", "/js/main.js", "/api/me", "/healthz", "/metrics"] {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let headers = response.headers();
        assert_eq!(headers["x-content-type-options"], "nosniff", "{path}");
        assert_eq!(headers["x-frame-options"], "DENY", "{path}");
        let policy = headers["content-security-policy"].to_str().unwrap();
        assert!(policy.contains("frame-ancestors 'none'"), "{path} {policy}");
        assert!(
            policy.contains("style-src-attr 'unsafe-inline'"),
            "{path} {policy}"
        );
        assert_eq!(headers["referrer-policy"], "no-referrer", "{path}");
        assert_eq!(
            headers["permissions-policy"], "camera=(), microphone=(), geolocation=()",
            "{path}"
        );
        assert!(headers.get("strict-transport-security").is_none(), "{path}");
    }
    drop(app);

    let mut enabled = config(&dir, &Options::default());
    enabled.hsts = true;
    let state = koreograf::boot(enabled).unwrap();
    let app = koreograf::router(state);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.headers()["strict-transport-security"],
        "max-age=31536000"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_can_edit_an_execution_environment() {
    let harness = TestApp::boot("env", Options::default());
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
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();
    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/environments",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let id = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "AWX-EE")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let image = "quay.io/ansible/awx-ee@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "EE neu",
            "image": image,
            "tool": "ansible",
            "pull_policy": "always",
            "network": "koreograf_default",
            "description": "angepasst"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["name"], "EE neu");
    assert_eq!(updated["image"], image);
    assert_eq!(updated["pull_policy"], "always");
    assert_eq!(updated["network"], "koreograf_default");
    assert_eq!(updated["scope"], "team");
    assert_eq!(updated["team_id"].as_str(), Some(team.as_str()));
    assert!(updated["organization_id"].is_null());
    let (status, again, _) = call(
        &app,
        "GET",
        &format!("/api/environments/{id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["description"], "angepasst");
    assert_eq!(again["network"], "koreograf_default");
    let (status, rejected, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "EE neu",
            "image": "bad image",
            "tool": "ansible",
            "pull_policy": "always"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "image_is_not_a_reference");
    assert_eq!(rejected["vars"]["field"], "image");
    let (status, rejected, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "EE neu",
            "image": image,
            "tool": "ansible",
            "pull_policy": "always",
            "network": "--net=host"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "the_network_name_is_invalid");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn environment_images_must_be_oci_references() {
    let harness = TestApp::boot("env-image", Options::default());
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
    let environment = |name: &str, image: &str| {
        json!({
            "name": name,
            "image": image,
            "tool": "ansible",
            "pull_policy": "if_not_present"
        })
    };
    let invalid = [
        "./execution-environment",
        "../execution-environment",
        "image with space",
        "/var/lib/koreograf/ee.tar",
        "https://quay.io/example/ee",
        "quay.io/Example/ee:1",
        "quay.io/example/",
    ];
    for (index, image) in invalid.iter().enumerate() {
        let (status, error, _) = call(
            &app,
            "POST",
            "/api/environments",
            Some(&cookie),
            Some(&team),
            Some(environment(&format!("Bad {index}"), image)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{image}: {error}");
        assert_eq!(error["error"], "image_is_not_a_reference", "{image}");
        assert_eq!(error["vars"]["field"], "image", "{image}");
    }

    let valid = [
        "quay.io/example/ee:1",
        "localhost:5000/team/ee:latest",
        "library/alpine:3.20",
        "ghcr.io/example/ee@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    ];
    let mut first_id = String::new();
    for (index, image) in valid.iter().enumerate() {
        let (status, created, _) = call(
            &app,
            "POST",
            "/api/environments",
            Some(&cookie),
            Some(&team),
            Some(environment(&format!("Valid {index}"), image)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{image}: {created}");
        assert_eq!(created["image"], *image);
        if index == 0 {
            first_id = created["id"].as_str().unwrap().to_string();
        }
    }

    for (index, image) in invalid.iter().enumerate() {
        let (status, error, _) = call(
            &app,
            "PUT",
            &format!("/api/environments/{first_id}"),
            Some(&cookie),
            Some(&team),
            Some(environment(&format!("Bad {index}"), image)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{image}: {error}");
        assert_eq!(error["error"], "image_is_not_a_reference", "{image}");
        assert_eq!(error["vars"]["field"], "image", "{image}");
    }
    let digest = "ghcr.io/example/ee:1@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{first_id}"),
        Some(&cookie),
        Some(&team),
        Some(environment("Valid", digest)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["image"], digest);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_environment_tool_limits_the_templates_that_can_use_it() {
    let harness = TestApp::boot("env-tool", Options::default());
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
    let team = me["teams"][0]["id"].as_str().unwrap();

    let (status, environment, _) = call(
        &app,
        "POST",
        "/api/environments",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Tofu",
            "image": "ghcr.io/opentofu/opentofu:latest",
            "tool": "opentofu"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{environment}");
    assert_eq!(environment["tool"], "opentofu");
    let environment_id = environment["id"].as_str().unwrap();

    let (status, rejected, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Ansible",
            "tool": "ansible",
            "entrypoint": "site.yml",
            "environment_id": environment_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(
        rejected["error"],
        "the_execution_environment_is_for_another_tool"
    );

    let (status, accepted, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Tofu",
            "tool": "opentofu",
            "entrypoint": "module",
            "environment_id": environment_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{accepted}");
    assert_eq!(accepted["environment_id"], environment_id);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn editing_an_environment_clears_a_tool_default_it_no_longer_fits() {
    let harness = TestApp::boot("env-default-edit", Options::default());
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
    let team = me["teams"][0]["id"].as_str().unwrap();

    let (status, environment, _) = call(
        &app,
        "POST",
        "/api/environments",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Default EE",
            "image": "quay.io/ansible/awx-ee:latest",
            "tool": "ansible",
            "scope": "global"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{environment}");
    let id = environment["id"].as_str().unwrap();

    let settings_body = |ansible: &str, opentofu: &str| {
        json!({
            "ldap": {"url": "", "mode": "ldap"},
            "proxy": {"url": ""},
            "runner": "local",
            "job_timeout_secs": 60,
            "default_environment_ansible": ansible,
            "default_environment_opentofu": opentofu
        })
    };

    let (status, settings, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        Some(team),
        Some(settings_body(id, "")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(settings["default_environment_ansible"], id);

    let (status, renamed, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{id}"),
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Default EE renamed",
            "image": "quay.io/ansible/awx-ee:latest",
            "tool": "ansible",
            "scope": "global"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["name"], "Default EE renamed");
    let (status, kept, _) = call(
        &app,
        "GET",
        "/api/settings",
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["default_environment_ansible"], id);

    let (status, changed, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{id}"),
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Default EE renamed",
            "image": "ghcr.io/opentofu/opentofu:latest",
            "tool": "opentofu",
            "scope": "global"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["tool"], "opentofu");
    let (status, cleared, _) = call(
        &app,
        "GET",
        "/api/settings",
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    assert_eq!(cleared["default_environment_ansible"], "");

    let (status, again, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        Some(team),
        Some(settings_body("", id)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["default_environment_opentofu"], id);

    let (status, moved, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{id}"),
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Default EE renamed",
            "image": "ghcr.io/opentofu/opentofu:latest",
            "tool": "opentofu",
            "scope": "team"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["scope"], "team");
    let (status, cleared, _) = call(
        &app,
        "GET",
        "/api/settings",
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    assert_eq!(cleared["default_environment_opentofu"], "");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_opentofu_template_without_an_environment_uses_the_tool_default() {
    let harness = TestApp::boot("env-default", Options::default());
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
    let team = me["teams"][0]["id"].as_str().unwrap();

    let (status, environment, _) = call(
        &app,
        "POST",
        "/api/environments",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Tofu default",
            "image": "ghcr.io/opentofu/opentofu:latest",
            "tool": "opentofu",
            "scope": "global"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{environment}");
    let environment_id = environment["id"].as_str().unwrap();

    let (status, settings, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        Some(team),
        Some(json!({
            "ldap": {"url": "", "mode": "ldap"},
            "proxy": {"url": ""},
            "runner": "local",
            "job_timeout_secs": 60,
            "default_environment_opentofu": environment_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(settings["default_environment_opentofu"], environment_id);

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Tofu ohne Umgebung",
            "tool": "opentofu",
            "entrypoint": "module"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    assert!(template["environment_id"].is_null());
    assert_eq!(template["no_environment"], false);
    let template_id = template["id"].as_str().unwrap();

    let job = launch_and_wait(&app, &cookie, team, template_id).await;
    assert_eq!(job["parameters"]["environment_id"], environment_id);
    assert_eq!(job["parameters"]["environment_name"], "Tofu default");
    assert_eq!(
        job["parameters"]["environment_image"],
        "ghcr.io/opentofu/opentofu:latest"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_install_seeds_a_default_environment_per_tool() {
    let harness = TestApp::boot("seeded-ee", Options::default());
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
    let team = me["teams"][0]["id"].as_str().unwrap();

    let (status, environments, _) = call(
        &app,
        "GET",
        "/api/environments",
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{environments}");
    let global = environments
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["scope"] == "global")
        .collect::<Vec<_>>();
    assert_eq!(global.len(), 3, "{environments}");
    for tool in ["ansible", "opentofu", "shell"] {
        assert!(
            global.iter().any(|row| row["tool"] == tool),
            "missing {tool}: {environments}"
        );
    }

    let (status, settings, _) = call(
        &app,
        "GET",
        "/api/settings",
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    for tool in ["ansible", "opentofu", "shell"] {
        let id = settings
            .get(format!("default_environment_{tool}"))
            .and_then(Value::as_str)
            .unwrap_or("");
        assert!(!id.is_empty(), "missing default for {tool}: {settings}");
        assert!(
            global
                .iter()
                .any(|row| row["id"] == id && row["tool"] == tool),
            "default for {tool} is not the seeded environment: {settings}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_without_a_default_environment_fails_before_it_starts() {
    let dir = temp_dir("no-default-ee");
    let mut cfg = config(&dir, &Options::default());
    cfg.container_image = true;
    let state = koreograf::boot(cfg).unwrap();
    let app = koreograf::router(state);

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

    let (status, cleared, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        Some(team),
        Some(json!({
            "ldap": {"url": "", "mode": "ldap"},
            "proxy": {"url": ""},
            "runner": "auto",
            "job_timeout_secs": 60,
            "default_environment_ansible": "",
            "default_environment_opentofu": "",
            "default_environment_shell": ""
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cleared}");

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Shell ohne Standard",
            "tool": "shell",
            "entrypoint": "run.sh"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap();

    let (status, rejected, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "no_default_execution_environment");
    assert_eq!(rejected["vars"]["tool"], "Shell");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_settings_reset_keeps_the_default_execution_environments() {
    let dir = temp_dir("reset-default-ee");
    let mut cfg = config(&dir, &Options::default());
    cfg.container_image = true;
    let state = koreograf::boot(cfg).unwrap();
    let app = koreograf::router(state);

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

    let (status, templates, _) = call(
        &app,
        "GET",
        "/api/templates",
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{templates}");
    let template_id = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Self-Heal")
        .and_then(|row| row["id"].as_str())
        .expect("the demo Ansible template")
        .to_string();

    let (status, reset, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        None,
        Some(json!({"reset": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reset}");
    for tool in ["ansible", "opentofu", "shell"] {
        let id = reset
            .get(format!("default_environment_{tool}"))
            .and_then(Value::as_str)
            .unwrap_or("");
        assert_eq!(id, format!("seeded-{tool}"), "{reset}");
    }

    let (status, launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_environment_tool_fails_the_job_before_the_container_starts() {
    let dir = temp_dir("env-tool-job");
    let mut cfg = config(&dir, &Options::default());
    cfg.runner = RunnerMode::Docker;
    let state = koreograf::boot(cfg).unwrap();
    let app = koreograf::router(state);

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

    let (status, environment, _) = call(
        &app,
        "POST",
        "/api/environments",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Any",
            "image": "quay.io/example/any:1",
            "tool": "shell"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{environment}");
    let environment_id = environment["id"].as_str().unwrap();

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Shell",
            "tool": "shell",
            "entrypoint": "",
            "environment_id": environment_id,
            "spec": {"script": "true"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap();

    let (status, changed, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{environment_id}"),
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Any",
            "image": "quay.io/example/any:1",
            "tool": "ansible"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["tool"], "ansible");

    let job = launch_and_wait(&app, &cookie, team, template_id).await;
    assert_eq!(job["status"], "failed", "{}", job["events"]);
    assert!(
        has_line(
            &job,
            "system",
            "the_execution_environment_is_for_another_tool"
        ),
        "{}",
        job["events"]
    );
    assert!(
        !job["events"]
            .as_array()
            .is_some_and(|events| events.iter().any(|event| event["line"]
                .as_str()
                .is_some_and(|line| line.starts_with("Execution Environment ")))),
        "{}",
        job["events"]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn environment_scopes_follow_the_selected_team() {
    let harness = TestApp::boot("env-scope", Options::default());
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
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();
    let org_id = me["teams"][0]["organization_id"]
        .as_str()
        .unwrap()
        .to_string();
    let org_name = me["teams"][0]["organization_name"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, other_org, _) = call(
        &app,
        "POST",
        "/api/organizations",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Andere", "description": ""})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other_org}");
    let other_org_id = other_org["id"].as_str().unwrap();
    let (status, sibling, _) = call(
        &app,
        "POST",
        "/api/teams",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Betrieb",
            "description": "Gleiches Organisation",
            "organization_id": org_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sibling}");
    let sibling = sibling["id"].as_str().unwrap().to_string();
    let (status, foreign, _) = call(
        &app,
        "POST",
        "/api/teams",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Nacht",
            "description": "Andere Organisation",
            "organization_id": other_org_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{foreign}");
    let foreign = foreign["id"].as_str().unwrap().to_string();

    let (status, _user, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "ada",
            "display_name": "Ada",
            "password": "ada-secret-1",
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    for (target, role) in [(&team, "owner"), (&sibling, "owner")] {
        let (status, joined, _) = call(
            &app,
            "POST",
            &format!("/api/teams/{target}/members"),
            Some(&cookie),
            Some(&team),
            Some(json!({"username": "ada", "role": role})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{joined}");
    }
    let (status, ada_me, ada_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "ada", "password": "ada-secret-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ada_me}");
    let ada_cookie = ada_cookie.expect("ada cookie");

    let (status, private_env, _) = call(
        &app,
        "POST",
        "/api/environments",
        Some(&ada_cookie),
        Some(&team),
        Some(json!({
            "name": "Privat",
            "image": "quay.io/example/private:1",
            "tool": "ansible",
            "pull_policy": "never"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{private_env}");
    assert_eq!(private_env["scope"], "team");
    assert_eq!(private_env["team_id"].as_str(), Some(team.as_str()));
    assert!(private_env["organization_id"].is_null());
    let private_id = private_env["id"].as_str().unwrap().to_string();

    for network in ["host", "container:koreograf-koreograf-1"] {
        let (status, denied_network, _) = call(
            &app,
            "POST",
            "/api/environments",
            Some(&ada_cookie),
            Some(&team),
            Some(json!({
                "name": "Privilegiert",
                "image": "quay.io/example/private:1",
                "tool": "ansible",
                "network": network
            })),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{denied_network}");
        assert_eq!(denied_network["error"], "you_are_not_allowed_to_do_this");
    }
    let (status, denied_update, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{private_id}"),
        Some(&ada_cookie),
        Some(&team),
        Some(json!({
            "name": "Privat",
            "image": "quay.io/example/private:1",
            "tool": "ansible",
            "network": "host"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied_update}");
    assert_eq!(denied_update["error"], "you_are_not_allowed_to_do_this");
    let (status, admin_network, _) = call(
        &app,
        "POST",
        "/api/environments",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Hostnetz",
            "image": "quay.io/example/host:1",
            "tool": "ansible",
            "network": "host"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{admin_network}");
    assert_eq!(admin_network["network"], "host");

    let (status, org_env, _) = call(
        &app,
        "POST",
        "/api/environments",
        Some(&ada_cookie),
        Some(&team),
        Some(json!({
            "name": "Orga",
            "image": "quay.io/example/orga:1",
            "tool": "shell",
            "scope": "organization"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{org_env}");
    assert_eq!(org_env["scope"], "organization");
    assert_eq!(org_env["organization_id"], org_id);
    assert_eq!(org_env["organization_name"], org_name);
    assert!(org_env["team_id"].is_null());
    let org_env_id = org_env["id"].as_str().unwrap().to_string();

    let (status, denied_global, _) = call(
        &app,
        "POST",
        "/api/environments",
        Some(&ada_cookie),
        Some(&team),
        Some(json!({
            "name": "Nicht global",
            "image": "quay.io/example/nope:1",
            "tool": "ansible",
            "scope": "global"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied_global}");
    assert_eq!(denied_global["error"], "you_are_not_allowed_to_do_this");
    let (status, bad_scope, _) = call(
        &app,
        "POST",
        "/api/environments",
        Some(&ada_cookie),
        Some(&team),
        Some(json!({
            "name": "Kaputt",
            "image": "quay.io/example/bad:1",
            "tool": "ansible",
            "scope": "world"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad_scope}");
    assert_eq!(bad_scope["error"], "scope_is_team_organization_or_global");

    let (status, global_env, _) = call(
        &app,
        "POST",
        "/api/environments",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Geteilt",
            "image": "quay.io/example/global:1",
            "tool": "shell",
            "scope": "global"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{global_env}");
    assert_eq!(global_env["scope"], "global");
    assert!(global_env["team_id"].is_null());
    assert!(global_env["organization_id"].is_null());
    let global_id = global_env["id"].as_str().unwrap().to_string();

    let names = |list: &Value| {
        list.as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let (status, home, _) = call(
        &app,
        "GET",
        "/api/environments",
        Some(&ada_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{home}");
    let home_names = names(&home);
    assert!(home_names.contains(&"AWX-EE".to_string()), "{home}");
    assert!(home_names.contains(&"Privat".to_string()));
    assert!(home_names.contains(&"Orga".to_string()));
    assert!(home_names.contains(&"Geteilt".to_string()));
    let rank = |scope: &str| match scope {
        "global" => 0,
        "organization" => 1,
        "team" => 2,
        _ => 9,
    };
    let scopes = home
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["scope"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(scopes.windows(2).all(|pair| rank(pair[0]) <= rank(pair[1])));

    let (status, same_org, _) = call(
        &app,
        "GET",
        "/api/environments",
        Some(&ada_cookie),
        Some(&sibling),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{same_org}");
    let same_names = names(&same_org);
    assert!(same_names.contains(&"Geteilt".to_string()), "{same_org}");
    assert!(same_names.contains(&"Orga".to_string()), "{same_org}");
    assert!(!same_names.iter().any(|name| name == "Privat"));
    assert!(!same_names.iter().any(|name| name == "AWX-EE"));

    let (status, other, _) = call(
        &app,
        "GET",
        "/api/environments",
        Some(&cookie),
        Some(&foreign),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{other}");
    let other_names = names(&other);
    assert!(other_names.contains(&"Geteilt".to_string()), "{other}");
    assert!(!other_names.iter().any(|name| name == "Orga"));
    assert!(!other_names.iter().any(|name| name == "Privat"));
    assert!(!other_names.iter().any(|name| name == "AWX-EE"));

    let (status, seen, _) = call(
        &app,
        "GET",
        &format!("/api/environments/{global_id}"),
        Some(&ada_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{seen}");
    assert_eq!(seen["scope"], "global");
    let (status, forbidden, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{global_id}"),
        Some(&ada_cookie),
        Some(&team),
        Some(json!({
            "name": "Geteilt",
            "image": "quay.io/example/global:1",
            "tool": "shell",
            "scope": "global"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{forbidden}");
    assert_eq!(forbidden["error"], "you_are_not_allowed_to_do_this");
    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/environments/{global_id}"),
        Some(&ada_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, hidden, _) = call(
        &app,
        "GET",
        &format!("/api/environments/{private_id}"),
        Some(&cookie),
        Some(&foreign),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{hidden}");

    let (status, kept, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{org_env_id}"),
        Some(&ada_cookie),
        Some(&team),
        Some(json!({
            "name": "Orga",
            "image": "quay.io/example/orga:2",
            "tool": "shell",
            "description": "bleibt"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["scope"], "organization");
    assert_eq!(kept["image"], "quay.io/example/orga:2");
    let (status, promote, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{org_env_id}"),
        Some(&ada_cookie),
        Some(&team),
        Some(json!({
            "name": "Orga",
            "image": "quay.io/example/orga:2",
            "tool": "shell",
            "scope": "global"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{promote}");
    let (status, still_org, _) = call(
        &app,
        "GET",
        &format!("/api/environments/{org_env_id}"),
        Some(&ada_cookie),
        Some(&sibling),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{still_org}");
    assert_eq!(still_org["scope"], "organization");
    let (status, sibling_edit, _) = call(
        &app,
        "PUT",
        &format!("/api/environments/{org_env_id}"),
        Some(&ada_cookie),
        Some(&sibling),
        Some(json!({
            "name": "Orga",
            "image": "quay.io/example/orga:3",
            "tool": "shell",
            "description": "geschwister"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sibling_edit}");
    assert_eq!(sibling_edit["scope"], "organization");
    assert_eq!(sibling_edit["organization_id"], org_id);

    let shell = |name: &str, environment_id: &str| {
        json!({
            "name": name,
            "tool": "shell",
            "entrypoint": "",
            "environment_id": environment_id,
            "spec": {"script": "true"}
        })
    };
    let (status, used, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&foreign),
        Some(shell("Mit Global", &global_id)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{used}");
    assert_eq!(used["environment_id"], global_id);
    let (status, blocked, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&foreign),
        Some(shell("Mit Orga", &org_env_id)),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{blocked}");
    assert_eq!(
        blocked["error"],
        "the_execution_environment_is_not_visible_to_this"
    );
    let (status, allowed, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&ada_cookie),
        Some(&sibling),
        Some(shell("Mit Orga erlaubt", &org_env_id)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{allowed}");
    assert_eq!(allowed["environment_id"], org_env_id);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_privileged_environment_network_is_refused_for_a_non_admin_launch() {
    let dir = temp_dir("env-network-admin");
    let mut cfg = config(&dir, &Options::default());
    cfg.local_jobs = LocalJobs::Admins;
    cfg.runner = RunnerMode::Docker;
    let state = koreograf::boot(cfg).unwrap();
    let app = koreograf::router(state);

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

    let (status, _user, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "owner",
            "display_name": "Owner",
            "password": "owner-pass",
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, joined, _) = call(
        &app,
        "POST",
        &format!("/api/teams/{team}/members"),
        Some(&cookie),
        Some(&team),
        Some(json!({"username": "owner", "role": "owner"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{joined}");
    let (status, owner_me, owner_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "owner", "password": "owner-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{owner_me}");
    let owner_cookie = owner_cookie.expect("owner cookie");

    let (status, environment, _) = call(
        &app,
        "POST",
        "/api/environments",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Hostnetz",
            "image": "quay.io/example/host:1",
            "tool": "shell",
            "network": "host"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{environment}");
    let environment_id = environment["id"].as_str().unwrap();
    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Mit Hostnetz",
            "tool": "shell",
            "entrypoint": "",
            "environment_id": environment_id,
            "spec": {"script": "true"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap();

    let job = launch_and_wait(&app, &owner_cookie, &team, template_id).await;
    assert_eq!(job["status"], "failed", "{}", job["events"]);
    assert!(
        has_line(
            &job,
            "system",
            "The execution environment network needs an administrator."
        ),
        "{}",
        job["events"]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn cross_origin_api_writes_are_refused() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    struct Call<'a> {
        method: &'a str,
        host: &'a str,
        origin: Option<&'a str>,
        referer: Option<&'a str>,
        cookie: Option<&'a str>,
        bearer: Option<&'a str>,
        team: &'a str,
        body: &'a str,
    }

    async fn send(app: axum::Router, call: Call<'_>) -> StatusCode {
        let mut builder = Request::builder()
            .method(call.method)
            .uri("/api/inventories")
            .header("x-team-id", call.team)
            .header("content-type", "application/json")
            .header("host", call.host);
        if let Some(cookie) = call.cookie {
            builder = builder.header("cookie", cookie);
        }
        if let Some(bearer) = call.bearer {
            builder = builder.header("authorization", format!("Bearer {bearer}"));
        }
        if let Some(origin) = call.origin {
            builder = builder.header("origin", origin);
        }
        if let Some(referer) = call.referer {
            builder = builder.header("referer", referer);
        }
        app.oneshot(builder.body(Body::from(call.body.to_string())).unwrap())
            .await
            .unwrap()
            .status()
    }

    async fn boot(
        name: &str,
        public_url: Vec<String>,
        nanos: u128,
    ) -> (axum::Router, String, String) {
        let dir = std::env::temp_dir().join(format!("koreograf-origin-{name}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = config(&dir, &Options::default());
        cfg.public_url = public_url;
        let state = koreograf::boot(cfg).unwrap();
        let app = koreograf::router(state);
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
        (app, cookie, team)
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let body = json!({"name": "Origin", "body": "[web]\nhost-1\n"}).to_string();

    let (app, cookie, team) = boot(
        "public",
        vec!["https://koreograf.example.com".to_string()],
        nanos,
    )
    .await;
    let status = send(
        app,
        Call {
            method: "POST",
            host: "127.0.0.1:8080",
            origin: Some("https://koreograf.example.com"),
            referer: None,
            cookie: Some(&cookie),
            bearer: None,
            team: &team,
            body: &body,
        },
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "configured public url");

    let (app, cookie, team) = boot("default", Vec::new(), nanos).await;
    let status = send(
        app.clone(),
        Call {
            method: "POST",
            host: "koreograf.test:8080",
            origin: Some("https://other.example"),
            referer: None,
            cookie: Some(&cookie),
            bearer: None,
            team: &team,
            body: &body,
        },
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "foreign origin");

    let login_body = json!({"username": "admin", "password": "test-admin-pass"}).to_string();
    let login = |origin: &str| {
        Request::builder()
            .method("POST")
            .uri("/api/v1/login")
            .header("content-type", "application/json")
            .header("host", "koreograf.test:8080")
            .header("origin", origin)
            .body(Body::from(login_body.clone()))
            .unwrap()
    };
    let status = app
        .clone()
        .oneshot(login("https://other.example"))
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::FORBIDDEN, "foreign origin on login");
    let status = app
        .clone()
        .oneshot(login("http://koreograf.test:8080"))
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::OK, "same origin on login");

    let status = send(
        app.clone(),
        Call {
            method: "POST",
            host: "koreograf.test:8080",
            origin: Some("http://koreograf.test:9999"),
            referer: None,
            cookie: Some(&cookie),
            bearer: None,
            team: &team,
            body: &body,
        },
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "other port");

    let status = send(
        app.clone(),
        Call {
            method: "POST",
            host: "koreograf.test",
            origin: Some("http://koreograf.test:9999"),
            referer: None,
            cookie: Some(&cookie),
            bearer: None,
            team: &team,
            body: &body,
        },
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "other port without a host port"
    );

    let status = send(
        app.clone(),
        Call {
            method: "POST",
            host: "koreograf.example.com",
            origin: Some("https://koreograf.example.com"),
            referer: None,
            cookie: Some(&cookie),
            bearer: None,
            team: &team,
            body: &body,
        },
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "host fallback assumes http until the public url or trusted proxy is set"
    );

    let status = send(
        app.clone(),
        Call {
            method: "POST",
            host: "koreograf.test:8080",
            origin: Some("null"),
            referer: None,
            cookie: Some(&cookie),
            bearer: None,
            team: &team,
            body: &body,
        },
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "opaque origin");

    let status = send(
        app.clone(),
        Call {
            method: "POST",
            host: "koreograf.test:8080",
            origin: None,
            referer: Some("https://other.example/page"),
            cookie: Some(&cookie),
            bearer: None,
            team: &team,
            body: &body,
        },
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "foreign referer");

    let referer_body = json!({"name": "Origin referer", "body": "[web]\nhost-r\n"}).to_string();
    let status = send(
        app.clone(),
        Call {
            method: "POST",
            host: "koreograf.test:8080",
            origin: None,
            referer: Some("http://koreograf.test:8080/page"),
            cookie: Some(&cookie),
            bearer: None,
            team: &team,
            body: &referer_body,
        },
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "same-origin referer");

    let ipv6_body = json!({"name": "Origin ipv6", "body": "[web]\nhost-6\n"}).to_string();
    let status = send(
        app.clone(),
        Call {
            method: "POST",
            host: "[::1]:8080",
            origin: Some("http://[::1]:8080"),
            referer: None,
            cookie: Some(&cookie),
            bearer: None,
            team: &team,
            body: &ipv6_body,
        },
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "ipv6 same origin");

    let body = json!({"name": "Origin two", "body": "[web]\nhost-2\n"}).to_string();
    let status = send(
        app.clone(),
        Call {
            method: "POST",
            host: "koreograf.test:8080",
            origin: None,
            referer: None,
            cookie: Some(&cookie),
            bearer: None,
            team: &team,
            body: &body,
        },
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "cookie without origin or referer"
    );

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "origin token"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["secret"].as_str().unwrap().to_string();

    let bearer_body = json!({"name": "Origin bearer", "body": "[web]\nhost-b\n"}).to_string();
    let status = send(
        app.clone(),
        Call {
            method: "POST",
            host: "koreograf.test:8080",
            origin: None,
            referer: None,
            cookie: None,
            bearer: Some(&token),
            team: &team,
            body: &bearer_body,
        },
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "bearer token without headers");

    let both_body = json!({"name": "Origin both", "body": "[web]\nhost-x\n"}).to_string();
    let status = send(
        app.clone(),
        Call {
            method: "POST",
            host: "koreograf.test:8080",
            origin: None,
            referer: None,
            cookie: Some(&cookie),
            bearer: Some(&token),
            team: &team,
            body: &both_body,
        },
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "bearer token wins over the cookie"
    );

    let status = send(
        app,
        Call {
            method: "DELETE",
            host: "koreograf.test:8080",
            origin: Some("https://other.example"),
            referer: None,
            cookie: Some(&cookie),
            bearer: None,
            team: &team,
            body: "",
        },
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "delete is guarded");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_trusted_proxy_uses_the_forwarded_proto() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let dir = temp_dir("proxy-origin");
    let mut cfg = config(&dir, &Options::default());
    cfg.trusted_proxy = true;
    let app = koreograf::router(koreograf::boot(cfg).unwrap());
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
    let body = json!({"name": "Proxy", "body": "[web]\nhost-1\n"}).to_string();

    let request = Request::builder()
        .method("POST")
        .uri("/api/inventories")
        .header("cookie", &cookie)
        .header("x-team-id", &team)
        .header("content-type", "application/json")
        .header("host", "127.0.0.1:8080")
        .header("x-forwarded-host", "koreograf.example.com")
        .header("x-forwarded-proto", "https")
        .header("origin", "https://koreograf.example.com")
        .body(Body::from(body))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_responses_have_the_documented_shape() {
    let harness = TestApp::boot("settings-shape", Options::default());
    let app = harness.app.clone();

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

    let body = json!({
        "ldap": {
            "url": "ldap://ldap.example.com",
            "mode": "ad",
            "bind_dn": "cn=svc,dc=example,dc=com",
            "bind_password": "bind-secret-value",
            "user_base": "ou=users,dc=example,dc=com",
            "user_filter": "(sAMAccountName={username})",
            "username_attr": "sAMAccountName",
            "group_attr": "memberOf",
            "group_base": "ou=groups,dc=example,dc=com",
            "starttls": true,
            "tls_insecure": false
        },
        "proxy": {
            "url": "http://proxy.example:3128",
            "username": "proxy-user",
            "password": "proxy-secret-value",
            "no_proxy": "localhost,127.0.0.1"
        },
        "runner": "docker",
        "job_timeout_secs": 90,
        "job_output_lines": 4000,
        "default_environment_ansible": "",
        "default_environment_opentofu": "",
        "default_environment_shell": "",
        "llm": {
            "enabled": true,
            "provider": "ollama",
            "base_url": "http://127.0.0.1:11434/v1",
            "model": "llama3",
            "api_key": "llm-secret-value"
        }
    });
    let expected = json!({
        "source": "saved",
        "ldap": {
            "url": "ldap://ldap.example.com",
            "mode": "ad",
            "bind_dn": "cn=svc,dc=example,dc=com",
            "bind_password_set": true,
            "user_base": "ou=users,dc=example,dc=com",
            "user_filter": "(sAMAccountName={username})",
            "username_attr": "sAMAccountName",
            "group_attr": "memberOf",
            "group_base": "ou=groups,dc=example,dc=com",
            "starttls": true,
            "tls_insecure": false
        },
        "proxy": {
            "url": "http://proxy.example:3128",
            "username": "proxy-user",
            "password_set": true,
            "no_proxy": "localhost,127.0.0.1",
            "unsupported_env": false
        },
        "runner": "docker",
        "job_timeout_secs": 90,
        "job_output_lines": 4000,
        "default_environment_ansible": "",
        "default_environment_opentofu": "",
        "default_environment_shell": "",
        "llm": {
            "enabled": true,
            "provider": "ollama",
            "base_url": "http://127.0.0.1:11434/v1",
            "model": "llama3",
            "api_key_set": true
        }
    });

    let (status, saved, _) = call(
        &app,
        "PUT",
        "/api/v1/settings",
        Some(&cookie),
        None,
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved, expected);
    for secret in [
        "bind-secret-value",
        "proxy-secret-value",
        "llm-secret-value",
    ] {
        assert!(!saved.to_string().contains(secret), "{saved}");
    }

    let (status, current, _) =
        call(&app, "GET", "/api/v1/settings", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{current}");
    assert_eq!(current, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn admin_settings_hide_secrets_and_apply_without_restart() {
    let harness = TestApp::boot("settings-smoke", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

    let (status, _, _) = call(&app, "GET", "/js/main.js", None, None, None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, denied, _) = call(&app, "GET", "/api/settings", None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{denied}");
    assert_eq!(denied["error"], "sign_in_is_required");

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

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "ada",
            "display_name": "Ada Lovelace",
            "password": "ada-secret-1",
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (status, ada_me, ada_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "ada", "password": "ada-secret-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ada_me}");
    let ada_cookie = ada_cookie.expect("ada session");
    let (status, forbidden, _) =
        call(&app, "GET", "/api/settings", Some(&ada_cookie), None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{forbidden}");
    assert_eq!(forbidden["error"], "you_are_not_allowed_to_do_this");

    let (status, current, _) = call(&app, "GET", "/api/settings", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{current}");
    assert_eq!(current["source"], "env");
    {
        let round_trip = current.clone();
        let (status, echoed, _) = call(
            &app,
            "PUT",
            "/api/settings",
            Some(&cookie),
            None,
            Some(round_trip),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "read-only fields rejected: {echoed}"
        );
    }
    assert_eq!(current["runner"], "local");
    assert_eq!(current["ldap"]["url"], "");
    assert!(current["ldap"].get("ca_file").is_none());
    assert_eq!(current["ldap"]["bind_password_set"], false);
    assert_eq!(current["proxy"]["password_set"], false);
    assert!(!current.to_string().contains("password\":"));

    let (status, blocked, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&ada_cookie),
        None,
        Some(json!({"reset": true})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{blocked}");

    let body = json!({
        "ldap": {
            "url": "ldap://ldap.example.com",
            "mode": "ad",
            "bind_dn": "cn=svc,dc=example,dc=com",
            "bind_password": "bind-secret-value",
            "user_base": "ou=users,dc=example,dc=com",
            "starttls": true,
            "tls_insecure": false
        },
        "proxy": {
            "url": "http://proxy.example:3128",
            "username": "proxy-user",
            "password": "proxy-secret-value",
            "no_proxy": "localhost,127.0.0.1"
        },
        "runner": "docker",
        "job_timeout_secs": 90,
        "job_output_lines": 4000
    });
    let (status, saved, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        None,
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let saved_text = saved.to_string();
    assert!(!saved_text.contains("bind-secret-value"), "{saved_text}");
    assert!(!saved_text.contains("proxy-secret-value"), "{saved_text}");
    assert_eq!(saved["source"], "saved");
    assert_eq!(saved["ldap"]["mode"], "ad");
    assert!(saved["ldap"].get("ca_file").is_none());
    assert_eq!(saved["ldap"]["user_filter"], "(sAMAccountName={username})");
    assert_eq!(saved["ldap"]["bind_password_set"], true);
    assert_eq!(saved["proxy"]["password_set"], true);
    assert_eq!(saved["proxy"]["url"], "http://proxy.example:3128");
    assert_eq!(saved["runner"], "docker");
    assert_eq!(saved["job_timeout_secs"], 90);
    assert_eq!(saved["job_output_lines"], 4000);
    assert!(saved["ldap"].get("bind_password").is_none());
    assert!(saved["proxy"].get("password").is_none());

    let (status, echoed, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        None,
        Some(saved.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{echoed}");
    assert_eq!(echoed["ldap"]["bind_password_set"], true);
    assert_eq!(echoed["proxy"]["password_set"], true);
    assert!(!echoed.to_string().contains("bind-secret-value"));
    assert!(!echoed.to_string().contains("proxy-secret-value"));

    let (status, partial, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        None,
        Some(json!({"job_timeout_secs": 60})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{partial}");
    assert_eq!(partial["error"], "the_settings_body_is_incomplete");
    assert_eq!(partial["vars"]["fields"], "ldap, proxy, runner");

    let (status, bad_runner, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        None,
        Some(json!({
            "ldap": {
                "url": "",
                "mode": "ldap"
            },
            "proxy": {
                "url": ""
            },
            "runner": "bogus",
            "job_timeout_secs": 60
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad_runner}");
    assert_eq!(bad_runner["error"], "the_runner_mode_is_invalid");

    let (status, overview, _) = call(
        &app,
        "GET",
        "/api/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert_eq!(overview["ldap"], true);
    assert_eq!(overview["runner_mode"], "docker");
    assert!(
        overview["runtime"].is_null()
            || overview["runtime"] == "docker"
            || overview["runtime"] == "podman",
        "{overview}"
    );
    assert_same_runner(&app, &cookie, &team, &overview).await;

    let (status, kept, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        None,
        Some(json!({
            "ldap": {
                "url": "ldap://ldap.example.com",
                "mode": "ad",
                "bind_dn": "cn=svc,dc=example,dc=com",
                "bind_password": "",
                "user_base": "ou=users,dc=example,dc=com"
            },
            "proxy": {
                "url": "http://proxy.example:3128",
                "username": "proxy-user",
                "password": "",
                "no_proxy": "localhost,127.0.0.1"
            },
            "runner": "docker",
            "job_timeout_secs": 90
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["ldap"]["bind_password_set"], true);
    assert_eq!(kept["proxy"]["password_set"], true);

    let (status, rejected, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        None,
        Some(json!({
            "ldap": {
                "url": "ldap://ldap.example.com",
                "mode": "ad",
                "bind_dn": "cn=svc,dc=example,dc=com",
                "user_base": "ou=users,dc=example,dc=com"
            },
            "proxy": {
                "url": "http://user:secret@proxy.example:3128",
                "username": "proxy-user"
            },
            "runner": "local",
            "job_timeout_secs": 45
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(
        rejected["error"],
        "put_the_credentials_in_their_own_fields_not"
    );
    let (status, still, _) = call(&app, "GET", "/api/settings", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{still}");
    assert_eq!(still["runner"], "docker");
    assert_eq!(still["proxy"]["password_set"], true);
    assert!(!still.to_string().contains("proxy-secret-value"));

    let (status, cleared, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        None,
        Some(json!({
            "ldap": {
                "url": "",
                "mode": "ldap",
                "bind_dn": "cn=svc,dc=example,dc=com",
                "user_base": "ou=users,dc=example,dc=com"
            },
            "proxy": {
                "url": "http://proxy.example:3128",
                "username": "proxy-user",
                "no_proxy": "localhost"
            },
            "runner": "auto",
            "job_timeout_secs": 30,
            "clear": ["ldap_bind_password", "proxy_password"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    assert_eq!(cleared["ldap"]["url"], "");
    assert_eq!(cleared["ldap"]["bind_password_set"], false);
    assert_eq!(cleared["proxy"]["password_set"], false);
    assert_eq!(cleared["runner"], "auto");

    let (status, overview, _) = call(
        &app,
        "GET",
        "/api/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert_eq!(overview["ldap"], false);
    assert_eq!(overview["runner_mode"], "auto");
    assert!(
        overview["runtime"].is_null()
            || overview["runtime"] == "docker"
            || overview["runtime"] == "podman",
        "{overview}"
    );
    assert_same_runner(&app, &cookie, &team, &overview).await;

    let (status, reset, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        None,
        Some(json!({"reset": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reset}");
    assert_eq!(reset["source"], "env");
    assert_eq!(reset["runner"], "local");
    assert_eq!(reset["job_timeout_secs"], 60);
    assert_eq!(reset["job_output_lines"], 8000);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn json_bodies_are_rejected_by_kind_and_objects_reject_arrays() {
    let harness = TestApp::boot("json-kind", Options::default());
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
    let health_id = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "Healthcheck")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let launch = format!("/api/templates/{health_id}/launch");

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Sleeper",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "sleep 30\necho should-not-run\n"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let sleeper_id = created["id"].as_str().unwrap();
    let sleeper_launch = format!("/api/templates/{sleeper_id}/launch");

    let (status, inventory, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Manual",
            "sources": [{"kind": "ini", "name": "Hosts", "body": "web-1\n"}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{inventory}");
    let source_id = inventory["sources"][0]["id"].as_str().unwrap();
    let source = format!(
        "/api/inventories/{}/sources/{source_id}",
        inventory["id"].as_str().unwrap()
    );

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
    let workflow_id = workflows.as_array().unwrap()[0]["id"].as_str().unwrap();
    let workflow_launch = format!("/api/workflows/{workflow_id}/launch");

    let before = job_count(&app, &cookie, &team).await;
    let invalid = (StatusCode::BAD_REQUEST, "json_body_invalid");
    let wrong_type = json!({"inventory_id": 1}).to_string();
    expect_json_error(
        &app,
        "POST",
        &launch,
        Some(&cookie),
        Some(&team),
        br#"{"limit":"#,
        invalid,
    )
    .await;
    expect_json_error(
        &app,
        "POST",
        &launch,
        Some(&cookie),
        Some(&team),
        b"",
        invalid,
    )
    .await;
    expect_json_error(
        &app,
        "POST",
        &launch,
        Some(&cookie),
        Some(&team),
        wrong_type.as_bytes(),
        invalid,
    )
    .await;
    expect_json_error(
        &app,
        "POST",
        &launch,
        Some(&cookie),
        Some(&team),
        b"[]",
        invalid,
    )
    .await;
    expect_json_error(
        &app,
        "POST",
        &launch,
        Some(&cookie),
        Some(&team),
        b"null",
        invalid,
    )
    .await;
    expect_json_error(&app, "POST", "/api/login", None, None, b"{}", invalid).await;
    expect_json_error(
        &app,
        "POST",
        &workflow_launch,
        Some(&cookie),
        Some(&team),
        b"[]",
        invalid,
    )
    .await;
    expect_json_error(
        &app,
        "PUT",
        &source,
        Some(&cookie),
        Some(&team),
        b"[]",
        invalid,
    )
    .await;
    let (status, patched, _) = call(
        &app,
        "PUT",
        &source,
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    assert_eq!(patched["sources"][0]["name"], "Hosts");

    let mut huge = vec![b' '; 2_097_152 + 64];
    huge[..1].copy_from_slice(b"{");
    expect_json_error(
        &app,
        "POST",
        &launch,
        Some(&cookie),
        Some(&team),
        &huge,
        (StatusCode::PAYLOAD_TOO_LARGE, "request_too_large"),
    )
    .await;
    let signed_out = (StatusCode::UNAUTHORIZED, "sign_in_is_required");
    expect_json_error(&app, "POST", &launch, None, Some(&team), &huge, signed_out).await;
    expect_json_error(&app, "POST", &launch, None, Some(&team), b"[]", signed_out).await;
    assert_eq!(job_count(&app, &cookie, &team).await, before);

    let (status, started, _) = call(
        &app,
        "POST",
        &sleeper_launch,
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let job_id = started["id"].as_str().unwrap();
    assert_eq!(job_count(&app, &cookie, &team).await, before + 1);
    let relaunch = format!("/api/jobs/{job_id}/relaunch");
    expect_json_error(
        &app,
        "POST",
        &relaunch,
        Some(&cookie),
        Some(&team),
        b"[]",
        invalid,
    )
    .await;
    assert_eq!(job_count(&app, &cookie, &team).await, before + 1);

    let (status, canceled, _) = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled");
    let (status, again, _) = call(
        &app,
        "POST",
        &relaunch,
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{again}");
    let again_id = again["id"].as_str().unwrap();
    assert_ne!(again_id, job_id);
    let (status, stopped, _) = call(
        &app,
        "POST",
        &format!("/api/jobs/{again_id}/cancel"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    assert_eq!(stopped["status"], "canceled");

    let (status, hooks, _) =
        call(&app, "GET", "/api/hooks", Some(&cookie), Some(&team), None).await;
    assert_eq!(status, StatusCode::OK, "{hooks}");
    let hook = &hooks.as_array().unwrap()[0];
    let (status, ignored, _) = call(
        &app,
        "POST",
        &format!(
            "/hooks/{}/{}",
            hook["id"].as_str().unwrap(),
            hook["token"].as_str().unwrap()
        ),
        None,
        None,
        Some(json!([])),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ignored}");
    assert_eq!(ignored["status"], "ignored");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_fields_are_rejected_on_write_endpoints() {
    let dir = temp_dir("unknown");
    let origin = temp_dir("unknown-origin");
    let mut cfg = config(&dir, &Options::default());
    cfg.project_roots.push(origin.clone());
    let state = koreograf::boot(cfg).unwrap();
    let app = koreograf::router(state);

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
    let organization = me["teams"][0]["organization_id"]
        .as_str()
        .unwrap()
        .to_string();

    let project = json!({
        "name": "Unknown project",
        "source_type": "git",
        "source": format!("file://{}", origin.display())
    });
    let mut rejected = project.clone();
    rejected["credential_name"] = json!("ignored");
    expect_unknown_field(
        &app,
        "POST",
        "/api/projects",
        Some(&cookie),
        Some(&team),
        &rejected,
        "credential_name",
    )
    .await;
    let (status, project, _) = call(
        &app,
        "POST",
        "/api/projects",
        Some(&cookie),
        Some(&team),
        Some(project),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().unwrap().to_string();

    let assignment = json!({"organization_id": organization, "team_ids": []});
    let mut rejected = assignment.clone();
    rejected["credential_name"] = json!("ignored");
    expect_unknown_field(
        &app,
        "PUT",
        &format!("/api/projects/{project_id}"),
        Some(&cookie),
        Some(&team),
        &rejected,
        "credential_name",
    )
    .await;
    let (status, assigned, _) = call(
        &app,
        "PUT",
        &format!("/api/projects/{project_id}"),
        Some(&cookie),
        Some(&team),
        Some(assignment),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{assigned}");

    let inventory = json!({"name": "Unknown inventory", "body": "[all]\nbox\n"});
    let mut rejected = inventory.clone();
    rejected["api_endpoint"] = json!("ignored");
    expect_unknown_field(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        &rejected,
        "api_endpoint",
    )
    .await;
    let (status, inventory, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(inventory),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{inventory}");
    let inventory_id = inventory["id"].as_str().unwrap().to_string();

    let update = json!({"name": "Unknown inventory", "body": ""});
    let mut rejected = update.clone();
    rejected["sources"] = json!([]);
    expect_unknown_field(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}"),
        Some(&cookie),
        Some(&team),
        &rejected,
        "sources",
    )
    .await;
    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}"),
        Some(&cookie),
        Some(&team),
        Some(update),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");

    let source = json!({"kind": "ini", "name": "Extra source", "body": "web-2\n"});
    let mut rejected = source.clone();
    rejected["group_name_prefix"] = json!(true);
    expect_unknown_field(
        &app,
        "POST",
        &format!("/api/inventories/{inventory_id}/sources"),
        Some(&cookie),
        Some(&team),
        &rejected,
        "group_name_prefix",
    )
    .await;
    let (status, inventory, _) = call(
        &app,
        "POST",
        &format!("/api/inventories/{inventory_id}/sources"),
        Some(&cookie),
        Some(&team),
        Some(source),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{inventory}");
    let source_id = inventory["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "Extra source")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let source_update = json!({"body": "web-3\n"});
    let mut rejected = source_update.clone();
    rejected["api_endpoint"] = json!("ignored");
    expect_unknown_field(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}"),
        Some(&cookie),
        Some(&team),
        &rejected,
        "api_endpoint",
    )
    .await;
    let (status, inventory, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}"),
        Some(&cookie),
        Some(&team),
        Some(source_update),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{inventory}");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mock = axum::Router::new().route("/api/dcim/devices/", axum::routing::get(nb_devices));
    tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });
    let netbox_credential = create_credential(
        &app,
        &cookie,
        &team,
        "Unknown NetBox",
        "netbox",
        json!({"token": "secret-token", "url": format!("http://{addr}")}),
    )
    .await;
    let netbox = json!({
        "name": "Unknown NetBox",
        "credential_id": netbox_credential,
        "query_filters": ["status=active"],
        "virtual_machines": false
    });
    let mut rejected = netbox.clone();
    rejected["group_name_prefix"] = json!(true);
    expect_unknown_field(
        &app,
        "POST",
        "/api/inventories/netbox",
        Some(&cookie),
        Some(&team),
        &rejected,
        "group_name_prefix",
    )
    .await;
    let (status, netbox, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox",
        Some(&cookie),
        Some(&team),
        Some(netbox),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{netbox}");

    let template = json!({
        "name": "Unknown template",
        "tool": "shell",
        "spec": {"script": "true"}
    });
    let mut rejected = template.clone();
    rejected["api_endpoint"] = json!("ignored");
    expect_unknown_field(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        &rejected,
        "api_endpoint",
    )
    .await;
    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(template),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();

    let template_update = json!({
        "name": "Unknown template changed",
        "tool": "shell",
        "spec": {"script": "true"}
    });
    let mut rejected = template_update.clone();
    rejected["api_endpoint"] = json!("ignored");
    expect_unknown_field(
        &app,
        "PUT",
        &format!("/api/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        &rejected,
        "api_endpoint",
    )
    .await;
    let (status, changed, _) = call(
        &app,
        "PUT",
        &format!("/api/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        Some(template_update),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");

    let mut rejected = daily_schedule("Unknown schedule");
    rejected["api_endpoint"] = json!("ignored");
    expect_unknown_field(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/schedules"),
        Some(&cookie),
        Some(&team),
        &rejected,
        "api_endpoint",
    )
    .await;
    let (status, schedule, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/schedules"),
        Some(&cookie),
        Some(&team),
        Some(daily_schedule("Unknown schedule")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{schedule}");
    let schedule_id = schedule["id"].as_str().unwrap().to_string();

    let mut rejected = daily_schedule("Unknown schedule changed");
    rejected["api_endpoint"] = json!("ignored");
    expect_unknown_field(
        &app,
        "PUT",
        &format!("/api/schedules/{schedule_id}"),
        Some(&cookie),
        Some(&team),
        &rejected,
        "api_endpoint",
    )
    .await;
    let (status, schedule, _) = call(
        &app,
        "PUT",
        &format!("/api/schedules/{schedule_id}"),
        Some(&cookie),
        Some(&team),
        Some(daily_schedule("Unknown schedule changed")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{schedule}");

    let credential = json!({
        "name": "Unknown credential",
        "kind": "ssh",
        "secret": {"username": "deploy", "password": "secret"}
    });
    let mut rejected = credential.clone();
    rejected["api_endpoint"] = json!("ignored");
    expect_unknown_field(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        &rejected,
        "api_endpoint",
    )
    .await;
    let (status, credential, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(credential),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{credential}");
    let credential_id = credential["id"].as_str().unwrap().to_string();

    let credential_update = json!({
        "name": "Unknown credential changed",
        "secret": {"username": "deploy", "password": "secret"}
    });
    let mut rejected = credential_update.clone();
    rejected["kind"] = json!("ssh");
    expect_unknown_field(
        &app,
        "PUT",
        &format!("/api/credentials/{credential_id}"),
        Some(&cookie),
        Some(&team),
        &rejected,
        "kind",
    )
    .await;
    let (status, credential, _) = call(
        &app,
        "PUT",
        &format!("/api/credentials/{credential_id}"),
        Some(&cookie),
        Some(&team),
        Some(credential_update),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{credential}");

    let mut rejected = json!({"reset": true});
    rejected["api_endpoint"] = json!("ignored");
    expect_unknown_field(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        None,
        &rejected,
        "api_endpoint",
    )
    .await;
    let (status, settings, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        None,
        Some(json!({"reset": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settings}");

    let hook = json!({
        "name": "Unknown hook",
        "match_alertname": "Alert",
        "match_status": "firing",
        "template_id": template_id
    });
    let mut rejected = hook.clone();
    rejected["api_endpoint"] = json!("ignored");
    expect_unknown_field(
        &app,
        "POST",
        "/api/hooks",
        Some(&cookie),
        Some(&team),
        &rejected,
        "api_endpoint",
    )
    .await;
    let (status, hook, _) = call(
        &app,
        "POST",
        "/api/hooks",
        Some(&cookie),
        Some(&team),
        Some(hook),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{hook}");

    let (status, workflow, _) = call(
        &app,
        "POST",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Unknown workflow",
            "graph": {"nodes": [], "edges": []}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    let workflow_id = workflow["id"].as_str().unwrap().to_string();
    let mut rejected = json!({
        "name": "Unknown workflow",
        "graph": {"nodes": [], "edges": []}
    });
    rejected["api_endpoint"] = json!("ignored");
    expect_unknown_field(
        &app,
        "PUT",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        &rejected,
        "api_endpoint",
    )
    .await;
    let (status, changed, _) = call(
        &app,
        "PUT",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Unknown workflow changed",
            "graph": {"nodes": [], "edges": []}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&origin);
}

#[test]
fn the_image_starts_the_binary_entrypoint_behind_a_static_init() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dockerfile = std::fs::read_to_string(root.join("Dockerfile")).expect("Dockerfile");
    assert!(!dockerfile.contains("entrypoint.sh"));
    assert!(dockerfile.contains("ARG TINI_VERSION=0.19.0"));
    assert!(dockerfile.contains("ARG TINI_SHA256_AMD64="));
    assert!(dockerfile.contains("ARG TINI_SHA256_ARM64="));
    assert!(dockerfile.contains(
        "https://github.com/krallin/tini/releases/download/v$TINI_VERSION/tini-static-$tini_arch"
    ));
    assert!(dockerfile.contains("install -D -m 755 /tmp/tini-static /out/sbin/tini"));
    assert!(dockerfile.contains("USER 10001:10001"));
    assert!(dockerfile.contains(
        "ENTRYPOINT [\"/sbin/tini\", \"--\", \"/usr/local/bin/koreograf\", \"entrypoint\"]"
    ));
    assert!(dockerfile.contains("CMD [\"koreograf\"]"));
    assert!(dockerfile.contains("CMD [\"/usr/local/bin/koreograf\", \"healthcheck\"]"));
    let docs = std::fs::read_to_string(root.join("docs/installation.md")).expect("installation.md");
    assert!(docs.contains("`/sbin/tini` is PID 1"));
    assert!(docs.contains("`user: \"10001:10001\"`"));
    assert!(docs.contains("koreograf entrypoint"));
    assert!(docs.contains("cargo run"));
}

#[test]
fn the_image_labels_name_the_version_and_the_source() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dockerfile = std::fs::read_to_string(root.join("Dockerfile")).expect("Dockerfile");
    assert!(dockerfile.contains("org.opencontainers.image.version=\"${VERSION}\""));
    assert!(dockerfile.contains("org.opencontainers.image.source=\"${SOURCE}\""));
    assert!(dockerfile.contains("org.opencontainers.image.revision=\"${GIT_SHA}\""));
    assert!(dockerfile.contains("KOREOGRAF_GIT_SHA=${GIT_SHA}"));
    assert!(dockerfile.contains("KOREOGRAF_BUILT_AT=${BUILT_AT}"));
    let version = env!("CARGO_PKG_VERSION");
    assert!(dockerfile.contains("# x-release-please-start-version"));
    assert!(dockerfile.contains(&format!("ARG VERSION={version}\n")));
    assert!(dockerfile.contains("# x-release-please-end"));
    assert!(!dockerfile.contains(&format!("ARG VERSION={version} #")));
    let release =
        std::fs::read_to_string(root.join(".github/workflows/release.yml")).expect("release.yml");
    assert!(release.contains("VERSION=${{ steps.tags.outputs.version }}"));
    assert!(release.contains("SOURCE=https://github.com/koreograf/koreograf"));
    assert!(release.contains("GIT_SHA=${{ steps.build-info.outputs.sha }}"));
    assert!(release.contains("BUILT_AT=${{ steps.build-info.outputs.date }}"));
}

#[test]
fn the_compose_service_restarts_after_a_daemon_restart() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let compose =
        std::fs::read_to_string(root.join("docker-compose.yml")).expect("docker-compose.yml");
    assert!(
        compose.contains("restart: unless-stopped"),
        "docker-compose.yml needs restart: unless-stopped"
    );
    let docs = std::fs::read_to_string(root.join("docs/installation.md")).expect("installation.md");
    assert!(
        docs.contains("`restart: unless-stopped`") && docs.contains("host reboot"),
        "docs/installation.md should state the restart behaviour"
    );
}

#[test]
fn the_compose_postgres_overlay_keeps_the_database_private() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let overlay = std::fs::read_to_string(root.join("docker-compose.postgres.yml"))
        .expect("docker-compose.postgres.yml");
    assert!(
        overlay.contains("image: postgres:17"),
        "the overlay should pin PostgreSQL to a supported major version"
    );
    assert!(
        !overlay.contains("ports:"),
        "the database must stay on the private Compose network"
    );
    assert!(
        !overlay.contains("POSTGRES_PASSWORD:") && !overlay.contains("password="),
        "the overlay must not inline a database password"
    );
    let base =
        std::fs::read_to_string(root.join("docker-compose.yml")).expect("docker-compose.yml");
    assert!(base.contains("read_only: true"));
    assert!(base.contains("user: \"10001:10001\""));
    assert!(base.contains("127.0.0.1:${KOREOGRAF_PORT:-8080}:8080"));
    assert!(
        !overlay.contains("read_only"),
        "the overlay must not set read_only; the base file owns the hardening"
    );
    assert!(
        overlay
            .lines()
            .all(|line| !line.trim_start().starts_with("user:")),
        "the overlay must not set user; the base file owns the hardening"
    );
    let docs =
        std::fs::read_to_string(root.join("docs/postgresql.md")).expect("docs/postgresql.md");
    assert!(
        docs.contains("docker compose -f docker-compose.yml -f docker-compose.postgres.yml up -d")
    );
    assert!(docs.contains("sslmode=disable"));
}

#[test]
fn the_packages_ship_a_systemd_unit_and_a_pinned_nfpm_config() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let nfpm = std::fs::read_to_string(root.join("packaging/nfpm.yaml")).expect("nfpm.yaml");
    assert!(nfpm.contains("version_schema: none"));
    assert!(nfpm.contains("openssh-client"));
    assert!(nfpm.contains("openssh-clients"));
    assert!(nfpm.contains("ca-certificates"));
    assert!(nfpm.contains("type: config|noreplace"));
    assert!(!nfpm.contains("type: ghost"));
    assert!(nfpm.contains("/lib/systemd/system/koreograf.service"));
    assert!(nfpm.contains("/etc/koreograf/koreograf.env"));
    let unit =
        std::fs::read_to_string(root.join("packaging/koreograf.service")).expect("unit file");
    assert!(unit.contains("User=koreograf"));
    assert!(unit.contains("Group=koreograf"));
    assert!(unit.contains("EnvironmentFile=/etc/koreograf/koreograf.env"));
    assert!(unit.contains("ExecStart=/usr/bin/koreograf"));
    assert!(unit.contains("Restart=on-failure"));
    assert!(!unit.contains("entrypoint"));
    let env = std::fs::read_to_string(root.join("packaging/koreograf.env")).expect("env file");
    assert!(env.contains("KOREOGRAF_DATA=/var/lib/koreograf"));
    assert!(env.contains("KOREOGRAF_BIND=127.0.0.1:8080"));
    let release =
        std::fs::read_to_string(root.join(".github/workflows/release.yml")).expect("release.yml");
    assert!(release.contains("NFPM_VERSION: 2.48.0"));
    assert!(release.contains("dist/koreograf_${version}_${PACKAGE_ARCH}.deb"));
    assert!(release.contains("dist/koreograf_${version}_${PACKAGE_ARCH}.rpm"));
    assert!(release.contains("gh release upload \"$TAG\" dist/*.deb dist/*.rpm"));
    assert!(release.contains("gh release view \"$TAG\" >/dev/null"));
    let ci = std::fs::read_to_string(root.join(".github/workflows/ci.yml")).expect("ci.yml");
    assert!(ci.contains("--packager deb"));
    assert!(!ci.contains("--packager rpm"));
    let docs = std::fs::read_to_string(root.join("docs/installation.md")).expect("installation.md");
    assert!(docs.contains("sudo apt install ./koreograf_<version>_amd64.deb"));
    assert!(docs.contains("sudo dnf install ./koreograf_<version>_amd64.rpm"));
}

#[tokio::test(flavor = "multi_thread")]
async fn version_is_available_without_signing_in() {
    let harness = TestApp::boot("version", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (status, body, _) = call(&app, "GET", "/api/version", None, None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn runner_preflight_is_admin_only_and_leaks_no_secrets() {
    let harness = TestApp::boot("preflight-smoke", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

    let (status, denied, _) = call(&app, "GET", "/api/runner/preflight", None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{denied}");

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
    let cookie = cookie.expect("admin cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, report, _) = call(
        &app,
        "GET",
        "/api/runner/preflight",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["mode"], "local");
    assert!(report["tools"]
        .as_array()
        .is_some_and(|tools| tools.len() == 5));
    assert!(report["runtime"].is_object());
    assert!(report["missing"].is_array());
    let body = report.to_string();
    assert!(!body.contains("KOREOGRAF_"), "{body}");
    assert!(!body.contains("\"PATH\""), "{body}");
    if let Ok(path) = std::env::var("PATH") {
        assert!(!body.contains(&path), "{body}");
    }

    let (status, overview, _) = call(
        &app,
        "GET",
        "/api/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert!(overview["preflight"].is_object(), "{overview}");
    assert_eq!(overview["preflight"]["ok"], report["ok"]);

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "preflight-viewer",
            "display_name": "Preflight Viewer",
            "password": "viewer-pass",
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (status, member, _) = call(
        &app,
        "POST",
        &format!("/api/teams/{team}/members"),
        Some(&cookie),
        Some(&team),
        Some(json!({"username": "preflight-viewer", "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{member}");
    let (status, viewer_me, viewer_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "preflight-viewer", "password": "viewer-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer_me}");
    let viewer_cookie = viewer_cookie.expect("viewer cookie");
    let (status, forbidden, _) = call(
        &app,
        "GET",
        "/api/runner/preflight",
        Some(&viewer_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{forbidden}");
    assert_eq!(forbidden["error"], "you_are_not_allowed_to_do_this");
    let (status, viewer_overview, _) = call(
        &app,
        "GET",
        "/api/overview",
        Some(&viewer_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer_overview}");
    assert!(viewer_overview["preflight"].is_null(), "{viewer_overview}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn dashboard_series_comes_from_stored_jobs_and_is_team_scoped() {
    let harness = TestApp::boot_sqlite("dashboard", Options::default());
    let state = harness.state.clone();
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
    let cookie = cookie.expect("admin cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, other, _) = call(
        &app,
        "POST",
        "/api/teams",
        Some(&cookie),
        None,
        Some(json!({"name": "Dashboard Other", "description": ""})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other}");
    let other_team = other["id"].as_str().unwrap().to_string();

    let (status, empty_team, _) = call(
        &app,
        "POST",
        "/api/teams",
        Some(&cookie),
        None,
        Some(json!({"name": "Dashboard Empty", "description": ""})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{empty_team}");
    let empty_team = empty_team["id"].as_str().unwrap().to_string();

    let now = Timestamp::now();
    let stamp = |ago: SignedDuration| (now - ago).strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let today = stamp(SignedDuration::ZERO);
    let yesterday = stamp(SignedDuration::from_hours(24) + SignedDuration::from_mins(1));
    let older = stamp(SignedDuration::from_hours(72) + SignedDuration::from_mins(1));
    {
        let db = state.db().expect("database");
        let add = |id: &str,
                   team_id: &str,
                   status: &str,
                   started: Option<&str>,
                   finished: Option<&str>| {
            db.execute(
                "INSERT INTO jobs (
                    id, team_id, name, tool, status, extra_vars, launched_by, trigger,
                    started_at, finished_at, created_at
                 ) VALUES (?1, ?2, ?1, 'shell', ?3, '{}', 'admin', 'manual', ?4, ?5, ?6)",
                (id, team_id, status, started, finished, today.as_str()),
            )
            .unwrap();
        };
        add(
            "today-successful",
            &team,
            "successful",
            Some(&today),
            Some(&today),
        );
        add("today-failed", &team, "failed", Some(&today), Some(&today));
        add(
            "today-canceled",
            &team,
            "canceled",
            Some(&today),
            Some(&today),
        );
        add("today-running", &team, "running", Some(&today), None);
        add(
            "yesterday-successful",
            &team,
            "successful",
            Some(&yesterday),
            Some(&yesterday),
        );
        add(
            "older-successful",
            &team,
            "successful",
            Some(&older),
            Some(&older),
        );
        add(
            "other-team-successful",
            &other_team,
            "successful",
            Some(&today),
            Some(&today),
        );
        add("pending-without-start", &team, "pending", None, None);
    }

    let cache_root = dir.join("cache").join(&team);
    std::fs::create_dir_all(cache_root.join("collections/ansible_collections/acme/tools")).unwrap();
    std::fs::create_dir_all(cache_root.join("roles/common")).unwrap();
    std::fs::create_dir_all(cache_root.join("tofu")).unwrap();
    std::fs::write(cache_root.join("tofu/provider.bin"), [0_u8; 123]).unwrap();

    let total = |series: &Value, key: &str| {
        series
            .as_array()
            .unwrap()
            .iter()
            .map(|day| day[key].as_u64().unwrap())
            .sum::<u64>()
    };

    let (status, day, _) = call(
        &app,
        "GET",
        "/api/dashboard?days=1&tz=UTC",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{day}");
    assert_eq!(day["range_days"], 1);
    assert_eq!(day["series"].as_array().unwrap().len(), 24);
    assert_eq!(day["series"][0]["date"], day["to"].as_str().unwrap()[..10]);
    assert_eq!(day["series"][0]["hour"], 0);
    assert_eq!(day["series"][23]["hour"], 23);
    assert_eq!(total(&day["series"], "successful"), 1);
    assert_eq!(total(&day["series"], "failed"), 1);
    assert_eq!(total(&day["series"], "canceled"), 1);
    assert_eq!(total(&day["series"], "started"), 4);
    assert_eq!(day["totals"]["finished"], 3);
    assert_eq!(day["totals"]["started"], 4);
    assert_eq!(day["totals"]["successful"], 1);
    assert_eq!(day["totals"]["failed"], 1);
    assert_eq!(day["totals"]["canceled"], 1);
    assert_eq!(day["by_template"], json!([]));
    assert_eq!(day["cache"]["collections"], 1);
    assert_eq!(day["cache"]["roles"], 1);
    assert_eq!(day["cache"]["tofu_bytes"], 123);

    let (status, week, _) = call(
        &app,
        "GET",
        "/api/dashboard?days=7&tz=UTC",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{week}");
    assert_eq!(week["range_days"], 7);
    assert_eq!(week["series"].as_array().unwrap().len(), 7);
    assert_eq!(total(&week["series"], "successful"), 3);
    assert_eq!(total(&week["series"], "failed"), 1);
    assert_eq!(total(&week["series"], "canceled"), 1);
    assert_eq!(total(&week["series"], "started"), 6);

    let (status, capped, _) = call(
        &app,
        "GET",
        "/api/dashboard?days=30&tz=UTC",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{capped}");
    assert_eq!(capped["range_days"], 14);
    assert_eq!(capped["series"].as_array().unwrap().len(), 14);
    assert_eq!(total(&capped["series"], "successful"), 3);

    let (status, defaulted, _) = call(
        &app,
        "GET",
        "/api/dashboard?tz=UTC",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{defaulted}");
    assert_eq!(defaulted["range_days"], 1);
    assert_eq!(defaulted["series"].as_array().unwrap().len(), 24);

    let (status, isolated, _) = call(
        &app,
        "GET",
        "/api/dashboard?days=7&tz=UTC",
        Some(&cookie),
        Some(&other_team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{isolated}");
    assert_eq!(total(&isolated["series"], "successful"), 1);
    assert_eq!(total(&isolated["series"], "started"), 1);
    assert_eq!(isolated["cache"]["tofu_bytes"], 0);

    let (status, empty, _) = call(
        &app,
        "GET",
        "/api/dashboard?days=14&tz=UTC",
        Some(&cookie),
        Some(&empty_team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty["range_days"], 14);
    assert_eq!(total(&empty["series"], "started"), 0);
    assert_eq!(total(&empty["series"], "successful"), 0);
    assert_eq!(empty["cache"]["collections"], 0);

    let (status, _viewer, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "dashboard-viewer",
            "display_name": "Dashboard Viewer",
            "password": "viewer-pass",
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _member, _) = call(
        &app,
        "POST",
        &format!("/api/teams/{team}/members"),
        Some(&cookie),
        Some(&team),
        Some(json!({"username": "dashboard-viewer", "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, viewer_me, viewer_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "dashboard-viewer", "password": "viewer-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer_me}");
    let viewer_cookie = viewer_cookie.expect("viewer cookie");
    let (status, viewer, _) = call(
        &app,
        "GET",
        "/api/dashboard?days=7&tz=UTC",
        Some(&viewer_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer}");
    assert_eq!(total(&viewer["series"], "successful"), 3);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn dashboard_by_template_and_hourly_series_are_team_scoped() {
    let harness = TestApp::boot_sqlite("dashboard-templates", Options::default());
    let state = harness.state.clone();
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
    let cookie = cookie.expect("admin cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, other, _) = call(
        &app,
        "POST",
        "/api/teams",
        Some(&cookie),
        None,
        Some(json!({"name": "Dashboard Templates Other", "description": ""})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other}");
    let other_team = other["id"].as_str().unwrap().to_string();

    let now = Timestamp::now();
    let stamp = |ago: SignedDuration| (now - ago).strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let finished = stamp(SignedDuration::ZERO);
    {
        let db = state.db().expect("database");
        let template = |id: &str, team_id: &str, name: &str| {
            db.execute(
                "INSERT INTO templates (id, team_id, name, tool, created_at)
                 VALUES (?1, ?2, ?3, 'shell', ?4)",
                (id, team_id, name, finished.as_str()),
            )
            .unwrap();
        };
        template("tpl-deploy", &team, "Deploy");
        template("tpl-migrate", &team, "Migrate");
        template("tpl-other", &other_team, "Other deploy");
        let add = |id: &str, team_id: &str, template_id: &str, status: &str, seconds: i64| {
            let started = stamp(SignedDuration::from_secs(seconds));
            db.execute(
                "INSERT INTO jobs (
                    id, team_id, template_id, name, tool, status, extra_vars, launched_by,
                    trigger, started_at, finished_at, created_at
                 ) VALUES (?1, ?2, ?3, ?1, 'shell', ?4, '{}', 'admin', 'manual', ?5, ?6, ?6)",
                (
                    id,
                    team_id,
                    template_id,
                    status,
                    started.as_str(),
                    finished.as_str(),
                ),
            )
            .unwrap();
        };
        add("deploy-ok", &team, "tpl-deploy", "successful", 30);
        add("deploy-failed", &team, "tpl-deploy", "failed", 90);
        add("migrate-ok", &team, "tpl-migrate", "successful", 10);
        add("other-failed", &other_team, "tpl-other", "failed", 20);
    }

    let (status, day, _) = call(
        &app,
        "GET",
        "/api/dashboard?days=1&tz=UTC",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{day}");
    assert_eq!(day["series"].as_array().unwrap().len(), 24);
    let hours: Vec<u64> = day["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["hour"].as_u64().unwrap())
        .collect();
    assert_eq!(hours, (0..24).collect::<Vec<_>>());
    assert_eq!(day["totals"]["finished"], 3);
    assert_eq!(day["totals"]["successful"], 2);
    assert_eq!(day["totals"]["failed"], 1);
    assert_eq!(day["totals"]["mean_duration"], 43);
    let templates = day["by_template"].as_array().unwrap();
    assert_eq!(templates.len(), 2);
    let deploy = templates
        .iter()
        .find(|item| item["name"] == "Deploy")
        .expect("deploy template");
    assert_eq!(deploy["runs"], 2);
    assert_eq!(deploy["failed"], 1);
    assert_eq!(deploy["avg_duration"], 60);
    let migrate = templates
        .iter()
        .find(|item| item["name"] == "Migrate")
        .expect("migrate template");
    assert_eq!(migrate["runs"], 1);
    assert_eq!(migrate["failed"], 0);
    assert_eq!(migrate["avg_duration"], 10);

    let (status, week, _) = call(
        &app,
        "GET",
        "/api/dashboard?days=7&tz=UTC",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{week}");
    assert_eq!(week["series"].as_array().unwrap().len(), 7);
    assert!(week["series"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["hour"].is_null()));
    assert_eq!(week["by_template"], day["by_template"]);

    let (status, other_day, _) = call(
        &app,
        "GET",
        "/api/dashboard?days=1&tz=UTC",
        Some(&cookie),
        Some(&other_team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{other_day}");
    assert_eq!(other_day["totals"]["finished"], 1);
    let other_templates = other_day["by_template"].as_array().unwrap();
    assert_eq!(other_templates.len(), 1);
    assert_eq!(other_templates[0]["name"], "Other deploy");
    assert_eq!(other_templates[0]["failed"], 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn dashboard_series_follows_the_request_timezone() {
    let harness = TestApp::boot_sqlite("dashboard-timezone", Options::default());
    let state = harness.state.clone();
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
    let cookie = cookie.expect("admin cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let now = Timestamp::now();
    let zone = TimeZone::get("Asia/Kathmandu").unwrap();
    let stamp = |ago: SignedDuration| (now - ago).strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let local_date = |ago: SignedDuration| {
        (now - ago)
            .to_zoned_datetime(zone.clone())
            .date()
            .to_string()
    };
    let add = |id: &str, status: &str, ago: SignedDuration| {
        let at = stamp(ago);
        let db = state.db().expect("database");
        db.execute(
            "INSERT INTO jobs (
                id, team_id, name, tool, status, extra_vars, launched_by, trigger,
                started_at, finished_at, created_at
             ) VALUES (?1, ?2, ?1, 'shell', ?3, '{}', 'admin', 'manual', ?4, ?4, ?4)",
            (id, team.as_str(), status, at.as_str()),
        )
        .unwrap();
    };
    add("recent", "successful", SignedDuration::ZERO);
    add("yesterday", "failed", SignedDuration::from_hours(26));
    add(
        "older",
        "canceled",
        SignedDuration::from_hours(72) + SignedDuration::from_hours(2),
    );

    let (status, week, _) = call(
        &app,
        "GET",
        "/api/dashboard?days=7&tz=Asia/Kathmandu",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{week}");
    assert_eq!(week["timezone"], "Asia/Kathmandu");
    assert_eq!(week["totals"]["started"], 3);
    assert_eq!(week["totals"]["finished"], 3);
    let entry = |date: &str| {
        week["series"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["date"] == date)
            .cloned()
            .unwrap_or_else(|| panic!("no bucket for {date}: {week}"))
    };
    let today = entry(&local_date(SignedDuration::ZERO));
    assert_eq!(today["started"], 1);
    assert_eq!(today["successful"], 1);
    let yesterday = entry(&local_date(SignedDuration::from_hours(26)));
    assert_eq!(yesterday["started"], 1);
    assert_eq!(yesterday["failed"], 1);
    let older = entry(&local_date(
        SignedDuration::from_hours(72) + SignedDuration::from_hours(2),
    ));
    assert_eq!(older["started"], 1);
    assert_eq!(older["canceled"], 1);

    let (status, day, _) = call(
        &app,
        "GET",
        "/api/dashboard?days=1&tz=Asia/Kathmandu",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{day}");
    assert_eq!(day["totals"]["started"], 1);
    assert_eq!(day["totals"]["finished"], 1);
    let hour = now.to_zoned_datetime(zone.clone()).hour();
    let bucket = day["series"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["hour"] == hour)
        .cloned()
        .unwrap();
    assert_eq!(bucket["started"], 1);
    assert_eq!(bucket["successful"], 1);

    let _ = std::fs::remove_dir_all(&dir);
}

async fn create_glance_other_team(app: &axum::Router, cookie: &str) -> String {
    let (status, organization, _) = call(
        app,
        "POST",
        "/api/organizations",
        Some(cookie),
        None,
        Some(json!({"name": "Glance Other", "description": ""})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{organization}");
    let (status, team, _) = call(
        app,
        "POST",
        "/api/teams",
        Some(cookie),
        None,
        Some(json!({
            "name": "Glance Other",
            "description": "",
            "organization_id": organization["id"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{team}");
    team["id"].as_str().unwrap().to_string()
}

async fn create_overview_team(app: &axum::Router, cookie: &str, name: &str) -> String {
    let (status, organization, _) = call(
        app,
        "POST",
        "/api/organizations",
        Some(cookie),
        None,
        Some(json!({"name": name, "description": ""})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{organization}");
    let (status, team, _) = call(
        app,
        "POST",
        "/api/teams",
        Some(cookie),
        None,
        Some(json!({
            "name": name,
            "description": "",
            "organization_id": organization["id"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{team}");
    team["id"].as_str().unwrap().to_string()
}

async fn create_overview_template(
    app: &axum::Router,
    cookie: &str,
    team: &str,
    name: &str,
) -> String {
    let (status, template, _) = call(
        app,
        "POST",
        "/api/v1/templates",
        Some(cookie),
        Some(team),
        Some(json!({
            "name": name,
            "description": "",
            "tool": "shell",
            "spec": {"script": "true"},
            "prompt_on_launch": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    template["id"].as_str().unwrap().to_string()
}

/// Returns the oldest pending, next-run, and missed timestamps.
fn seed_glance_rows(
    state: &koreograf::Shared,
    team: &str,
    other_team: &str,
) -> (String, String, String) {
    let now = Timestamp::now();
    let stamp = |offset: SignedDuration| (now + offset).strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let oldest = stamp(SignedDuration::from_hours(-3));
    let pending_recent = stamp(SignedDuration::from_hours(-1));
    let running = stamp(SignedDuration::from_mins(-5));
    let finished = stamp(SignedDuration::from_mins(-2));
    let stale = stamp(SignedDuration::from_hours(-240));
    let old_failed = stamp(SignedDuration::from_hours(-48));
    let future = stamp(SignedDuration::from_hours(48));
    let missed = stamp(SignedDuration::from_hours(-24));
    let created = stamp(SignedDuration::ZERO);
    let db = state.db().expect("database");
    let organization = |team_id: &str| -> String {
        db.query_row(
            "SELECT organization_id FROM teams WHERE id = ?1",
            [team_id],
            |row| row.get(0),
        )
        .unwrap()
    };

    let insert_job =
        |id: &str, team_id: &str, status: &str, created: &str, finished_at: Option<&str>| {
            db.execute(
                "INSERT INTO jobs (
                id, team_id, name, tool, status, extra_vars, launched_by, trigger,
                started_at, finished_at, created_at
             ) VALUES (?1, ?2, ?1, 'shell', ?3, '{}', 'admin', 'manual', ?5, ?5, ?4)",
                (id, team_id, status, created, finished_at),
            )
            .unwrap();
        };
    for index in 0..8 {
        insert_job(
            &format!("glance-finished-a-{index}"),
            team,
            "successful",
            &finished,
            Some(&finished),
        );
    }
    // Six failed jobs and one canceled job in the last 24 hours. They are older
    // than the eight successful recents, so only failed_items can show them.
    for index in 0..6 {
        let created_at =
            stamp(SignedDuration::from_hours(-6) + SignedDuration::from_mins(index * 10));
        let finished_at =
            stamp(SignedDuration::from_hours(-5) + SignedDuration::from_mins(index * 10));
        insert_job(
            &format!("glance-failed-a-{index}"),
            team,
            "failed",
            &created_at,
            Some(&finished_at),
        );
    }
    insert_job(
        "glance-canceled-a",
        team,
        "canceled",
        &stamp(SignedDuration::from_hours(-5)),
        Some(&stamp(SignedDuration::from_hours(-4))),
    );
    insert_job(
        "glance-failed-old-a",
        team,
        "failed",
        &old_failed,
        Some(&old_failed),
    );
    insert_job(
        "glance-failed-b",
        other_team,
        "failed",
        &stamp(SignedDuration::from_hours(-4)),
        Some(&stamp(SignedDuration::from_hours(-4))),
    );
    insert_job("glance-pending-a", team, "pending", &oldest, None);
    insert_job("glance-pending-a2", team, "pending", &pending_recent, None);
    insert_job("glance-running-a", team, "running", &running, None);
    insert_job("glance-pending-b", other_team, "pending", &oldest, None);
    insert_job("glance-running-b", other_team, "running", &running, None);

    let insert_schedule = |id: &str,
                           team_id: &str,
                           name: &str,
                           enabled: bool,
                           next_run_at: Option<&str>,
                           missed_at: Option<&str>| {
        db.execute(
            "INSERT INTO schedules (
                id, team_id, name, target_kind, target_id, timezone, start_date, start_time,
                frequency, weekdays, end_kind, enabled, next_run_at, missed_at,
                occurrence_count, created_by, created_at, updated_at, updated_by
             ) VALUES (?1, ?2, ?3, 'template', ?1, 'UTC', '2026-01-01', '06:00',
                'daily', '', 'never', ?4, ?5, ?6, 0, 'admin', ?7, ?7, '')",
            (
                id,
                team_id,
                name,
                enabled as i64,
                next_run_at,
                missed_at,
                &created,
            ),
        )
        .unwrap();
    };
    insert_schedule(
        "glance-schedule-upcoming-a",
        team,
        "Upcoming A",
        true,
        Some(&future),
        None,
    );
    insert_schedule(
        "glance-schedule-disabled-a",
        team,
        "Disabled A",
        false,
        Some(&future),
        None,
    );
    insert_schedule(
        "glance-schedule-missed-a",
        team,
        "Missed A",
        true,
        None,
        Some(&missed),
    );
    insert_schedule(
        "glance-schedule-upcoming-b",
        other_team,
        "Upcoming B",
        true,
        Some(&future),
        None,
    );
    insert_schedule(
        "glance-schedule-missed-b",
        other_team,
        "Missed B",
        true,
        None,
        Some(&missed),
    );

    let insert_inventory = |id: &str, team_id: &str, name: &str| {
        db.execute(
            "INSERT INTO inventories (
                id, team_id, name, body, created_at, last_sync_at, last_sync_status
             ) VALUES (?1, ?2, ?3, '', ?4, ?5, 'failed')",
            (id, team_id, name, &created, &missed),
        )
        .unwrap();
    };
    insert_inventory("glance-inv-a", team, "Inventory A");
    insert_inventory("glance-inv-b", other_team, "Inventory B");

    let insert_project = |id: &str, team_id: &str, name: &str| {
        db.execute(
            "INSERT INTO projects (
                id, team_id, organization_id, name, source_type, source, created_at,
                last_sync_at, last_sync_status
             ) VALUES (?1, ?2, ?3, ?4, 'path', '/tmp/glance', ?5, ?6, 'failed')",
            (id, team_id, organization(team_id), name, &created, &missed),
        )
        .unwrap();
    };
    insert_project("glance-project-a", team, "Project A");
    insert_project("glance-project-b", other_team, "Project B");

    let insert_host = |inventory: &str, team_id: &str, host: &str, result: &str, ts: &str| {
        db.execute(
            "INSERT INTO host_results (
                job_id, team_id, inventory_id, host, playbook, role, result, ts
             ) VALUES ('glance-job', ?1, ?2, ?3, 'site.yml', 'common', ?4, ?5)",
            (team_id, inventory, host, result, ts),
        )
        .unwrap();
        db.execute(
            "INSERT INTO host_latest (team_id, inventory_id, host, result, ts)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (team_id, inventory_id, host) DO UPDATE
             SET result = excluded.result, ts = excluded.ts
             WHERE excluded.ts >= host_latest.ts",
            (team_id, inventory, host, result, ts),
        )
        .unwrap();
    };
    insert_host("glance-inv-a", team, "web-a", "failed", &finished);
    insert_host(
        "glance-inv-a",
        team,
        "unreachable-a",
        "unreachable",
        &finished,
    );
    insert_host("glance-inv-a", team, "old-a", "ok", &stale);
    insert_host("glance-inv-a", team, "recovered-a", "failed", &stale);
    insert_host("glance-inv-a", team, "recovered-a", "ok", &finished);
    insert_host("glance-inv-b", other_team, "web-b", "failed", &finished);

    let insert_workflow = |id: &str, team_id: &str, name: &str| {
        db.execute(
            "INSERT INTO workflows (
                id, team_id, name, description, graph, created_at
             ) VALUES (?1, ?2, ?3, '', '{\"nodes\":[],\"edges\":[]}', ?4)",
            (id, team_id, name, &created),
        )
        .unwrap();
    };
    insert_workflow("glance-workflow-a", team, "Workflow A");
    insert_workflow("glance-workflow-b", other_team, "Workflow B");

    let insert_run = |id: &str,
                      workflow: &str,
                      team_id: &str,
                      status: &str,
                      created: &str,
                      finished: Option<&str>| {
        db.execute(
            "INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at
             ) VALUES (?1, ?2, ?3, ?1, ?4, '{}', 'admin', 'manual', ?5, ?6)",
            (id, workflow, team_id, status, created, finished),
        )
        .unwrap();
    };
    insert_run(
        "glance-run-running-a",
        "glance-workflow-a",
        team,
        "running",
        &pending_recent,
        None,
    );
    insert_run(
        "glance-run-failed-a",
        "glance-workflow-a",
        team,
        "failed",
        &finished,
        Some(&finished),
    );
    insert_run(
        "glance-run-old-failed-a",
        "glance-workflow-a",
        team,
        "failed",
        &old_failed,
        Some(&old_failed),
    );
    insert_run(
        "glance-run-running-b",
        "glance-workflow-b",
        other_team,
        "running",
        &pending_recent,
        None,
    );
    insert_run(
        "glance-run-failed-b",
        "glance-workflow-b",
        other_team,
        "failed",
        &finished,
        Some(&finished),
    );
    // More than a hundred newer successful runs must not hide the one failed
    // run from the count or the short list.
    for index in 0..105 {
        insert_run(
            &format!("glance-run-recent-a-{index}"),
            "glance-workflow-a",
            team,
            "successful",
            &finished,
            Some(&finished),
        );
    }
    // Eight busy runs must not push the failed run out of the short list.
    for index in 0..8 {
        insert_run(
            &format!("glance-run-running-extra-a-{index}"),
            "glance-workflow-a",
            team,
            "running",
            &pending_recent,
            None,
        );
    }

    (oldest, future, missed)
}

#[tokio::test(flavor = "multi_thread")]
async fn overview_glance_is_team_scoped_and_viewer_readable() {
    let harness = TestApp::boot_sqlite("overview-glance", Options::default());
    let state = harness.state.clone();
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
    let cookie = cookie.expect("admin cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();
    let other_team = create_glance_other_team(&app, &cookie).await;
    let (oldest, future, missed) = seed_glance_rows(&state, &team, &other_team);

    let (status, overview, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    let glance = &overview["glance"];
    let ids = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_string())
            .collect()
    };
    let names = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap().to_string())
            .collect()
    };

    assert_eq!(
        overview["counts"],
        json!({"projects": 2, "inventories": 2, "templates": 4}),
        "the onboarding counts are not scoped to the request team"
    );
    let (status, other, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&other_team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{other}");
    assert_eq!(
        other["counts"],
        json!({"projects": 1, "inventories": 1, "templates": 0}),
        "another team sees this team's onboarding counts"
    );

    assert_eq!(glance["jobs"]["running"], 1);
    assert_eq!(glance["jobs"]["pending"], 2);
    assert_eq!(glance["jobs"]["oldest_pending_at"], oldest);
    let busy = ids(&glance["jobs"]["items"]);
    assert_eq!(
        busy,
        vec![
            "glance-running-a".to_string(),
            "glance-pending-a".to_string(),
            "glance-pending-a2".to_string(),
        ]
    );
    assert!(!busy.contains(&"glance-pending-b".to_string()), "{busy:?}");
    assert!(
        !ids(&overview["jobs"]).contains(&"glance-pending-a".to_string()),
        "the old pending job is still in the latest eight"
    );

    assert_eq!(glance["jobs"]["failed_24h"], 6);
    assert_eq!(glance["jobs"]["successful_24h"], 8);
    assert_eq!(glance["jobs"]["finished_24h"], 15);
    let failed = ids(&glance["jobs"]["failed_items"]);
    assert_eq!(
        failed.len(),
        5,
        "failed_items ignores its limit: {failed:?}"
    );
    assert!(
        failed.contains(&"glance-canceled-a".to_string()),
        "{failed:?}"
    );
    assert!(
        !failed.contains(&"glance-failed-old-a".to_string()),
        "a job outside the window is listed: {failed:?}"
    );
    assert!(
        !failed.contains(&"glance-failed-b".to_string()),
        "another team's failed job is listed: {failed:?}"
    );
    assert!(
        !ids(&overview["jobs"]).contains(&"glance-failed-a-5".to_string()),
        "the failed job is among the eight recents"
    );
    let newest_failed = glance["jobs"]["failed_items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "glance-canceled-a")
        .expect("canceled job");
    assert_eq!(newest_failed["status"], "canceled");
    assert!(
        newest_failed["finished_at"].is_string(),
        "the failed item has no finish time"
    );

    assert_eq!(glance["concurrency"]["team_running"], 1);
    assert_eq!(glance["concurrency"]["team_limit"], 2);
    assert_eq!(glance["concurrency"]["global_running"], 2);
    assert_eq!(glance["concurrency"]["global_limit"], 4);

    assert_eq!(glance["schedules"]["next_run_at"], future);
    assert_eq!(glance["schedules"]["missed_count"], 1);
    let schedules = ids(&glance["schedules"]["items"]);
    assert!(
        schedules.contains(&"glance-schedule-upcoming-a".to_string()),
        "{schedules:?}"
    );
    assert!(
        schedules.contains(&"glance-schedule-missed-a".to_string()),
        "{schedules:?}"
    );
    assert!(
        !schedules.contains(&"glance-schedule-disabled-a".to_string()),
        "{schedules:?}"
    );
    assert!(
        !schedules.contains(&"glance-schedule-missed-b".to_string()),
        "{schedules:?}"
    );
    let missed_entry = glance["schedules"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "glance-schedule-missed-a")
        .expect("missed schedule");
    assert_eq!(missed_entry["missed_at"], missed);

    assert_eq!(glance["hosts"]["failed"], 2);
    assert_eq!(glance["hosts"]["stale"], 1);
    assert_eq!(glance["hosts"]["stale_after_days"], 7);
    let hosts: Vec<String> = glance["hosts"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["host"].as_str().unwrap().to_string())
        .collect();
    assert!(hosts.contains(&"web-a".to_string()), "{hosts:?}");
    assert!(hosts.contains(&"unreachable-a".to_string()), "{hosts:?}");
    assert!(hosts.contains(&"old-a".to_string()), "{hosts:?}");
    assert!(!hosts.contains(&"recovered-a".to_string()), "{hosts:?}");
    assert!(!hosts.contains(&"web-b".to_string()), "{hosts:?}");

    assert_eq!(names(&glance["syncs"]["projects"]), vec!["Project A"]);
    assert_eq!(names(&glance["syncs"]["inventories"]), vec!["Inventory A"]);
    assert_eq!(glance["workflows"]["running"], 9);
    assert_eq!(glance["workflows"]["failed"], 1);
    assert_eq!(glance["workflows"]["failed_window_hours"], 24);
    let runs = ids(&glance["workflows"]["items"]);
    assert!(
        runs.contains(&"glance-run-running-a".to_string()),
        "{runs:?}"
    );
    assert!(
        runs.contains(&"glance-run-failed-a".to_string()),
        "{runs:?}"
    );
    assert!(
        !runs.contains(&"glance-run-old-failed-a".to_string()),
        "{runs:?}"
    );
    assert!(
        !runs.contains(&"glance-run-failed-b".to_string()),
        "{runs:?}"
    );

    let (status, _viewer, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "glance-viewer",
            "display_name": "Glance Viewer",
            "password": "viewer-pass",
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _member, _) = call(
        &app,
        "POST",
        &format!("/api/teams/{team}/members"),
        Some(&cookie),
        Some(&team),
        Some(json!({"username": "glance-viewer", "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, viewer_me, viewer_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "glance-viewer", "password": "viewer-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer_me}");
    let viewer_cookie = viewer_cookie.expect("viewer cookie");
    let (status, viewer, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&viewer_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer}");
    assert_eq!(viewer["glance"]["jobs"]["pending"], 2);
    assert_eq!(viewer["glance"]["jobs"]["failed_24h"], 6);
    assert_eq!(
        viewer["glance"]["jobs"]["failed_items"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    assert_eq!(viewer["glance"]["hosts"]["failed"], 2);

    let (status, _, _) = call(
        &app,
        "DELETE",
        "/api/v1/inventories/glance-inv-a",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, deleted, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(
        deleted["glance"]["hosts"]["failed"], 0,
        "a deleted inventory still shows failed hosts"
    );
    assert_eq!(
        deleted["glance"]["hosts"]["stale"], 0,
        "a deleted inventory still shows stale hosts"
    );
    assert_eq!(deleted["glance"]["hosts"]["items"], json!([]));
    assert_eq!(deleted["glance"]["syncs"]["inventories"], json!([]));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn overview_recent_templates_are_team_scoped_and_distinct() {
    let harness = TestApp::boot_sqlite("overview-recent-templates", Options::default());
    let app = harness.app.clone();
    let state = harness.state.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let other_team = create_overview_team(&app, &cookie, "Overview Other").await;
    let fallback_team = create_overview_team(&app, &cookie, "Overview Fallback").await;

    let first = create_overview_template(&app, &cookie, &team, "Recent First").await;
    let second = create_overview_template(&app, &cookie, &team, "Recent Second").await;
    let old = create_overview_template(&app, &cookie, &team, "Recent Old").await;
    let other = create_overview_template(&app, &cookie, &other_team, "Recent Other").await;
    let fallback_a = create_overview_template(&app, &cookie, &fallback_team, "Fallback A").await;
    let fallback_b = create_overview_template(&app, &cookie, &fallback_team, "Fallback B").await;
    let fallback_c = create_overview_template(&app, &cookie, &fallback_team, "Fallback C").await;

    let now = Timestamp::now();
    let stamp = |minutes: i64| {
        (now - SignedDuration::from_mins(minutes))
            .strftime("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    };
    let newest = stamp(1);
    let older = stamp(5);
    {
        let db = state.db().expect("database");
        let insert = |id: &str,
                      team_id: &str,
                      template_id: &str,
                      status: &str,
                      created: &str,
                      finished: Option<&str>| {
            db.execute(
                "INSERT INTO jobs (
                    id, team_id, template_id, name, tool, status, extra_vars, launched_by, trigger,
                    created_at, finished_at
                 ) VALUES (?1, ?2, ?3, ?1, 'shell', ?4, '{}', 'admin', 'manual', ?5, ?6)",
                (id, team_id, template_id, status, created, finished),
            )
            .unwrap();
        };
        insert(
            "recent-job-first-new",
            &team,
            &first,
            "successful",
            &newest,
            Some(&newest),
        );
        insert(
            "recent-job-first-old",
            &team,
            &first,
            "failed",
            &older,
            Some(&older),
        );
        insert(
            "recent-job-second",
            &team,
            &second,
            "successful",
            &stamp(2),
            Some(&stamp(2)),
        );
        let old_launch = stamp(60 * 24 * 40);
        insert(
            "recent-job-old",
            &team,
            &old,
            "successful",
            &old_launch,
            Some(&old_launch),
        );
        insert(
            "recent-job-other",
            &other_team,
            &other,
            "successful",
            &newest,
            Some(&newest),
        );
        insert(
            "recent-job-fallback-running",
            &fallback_team,
            &fallback_c,
            "running",
            &newest,
            None,
        );
    }

    let ids = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_string())
            .collect()
    };
    let last_launched = |value: &Value, id: &str| -> Value {
        value
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .map(|item| item["last_launched_at"].clone())
            .unwrap_or(Value::Null)
    };

    let (status, overview, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    let recent = &overview["glance"]["recent_templates"];
    let recent_ids = ids(recent);
    assert!(
        (3..=5).contains(&recent_ids.len()),
        "the quick launch list is not filled: {recent_ids:?}"
    );
    let mut unique = recent_ids.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), recent_ids.len(), "{recent_ids:?}");
    assert_eq!(recent_ids[0], first, "the newest launch is not first");
    assert!(recent_ids.contains(&second), "{recent_ids:?}");
    assert!(
        !recent_ids.contains(&other),
        "another team's template is listed"
    );
    assert_eq!(
        recent_ids.iter().filter(|id| **id == first).count(),
        1,
        "a template with two jobs is listed twice"
    );
    assert_eq!(last_launched(recent, &first), newest);
    assert!(
        last_launched(recent, &old).is_null(),
        "a launch older than the window still counts"
    );

    let (status, other_overview, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&other_team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{other_overview}");
    let other_recent = &other_overview["glance"]["recent_templates"];
    assert_eq!(ids(other_recent), vec![other.clone()]);
    assert_eq!(last_launched(other_recent, &other), newest);

    let (status, fallback, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&fallback_team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{fallback}");
    let fallback_recent = &fallback["glance"]["recent_templates"];
    let fallback_ids = ids(fallback_recent);
    assert_eq!(fallback_ids.len(), 3, "{fallback_ids:?}");
    assert!(fallback_ids.contains(&fallback_a), "{fallback_ids:?}");
    assert!(fallback_ids.contains(&fallback_b), "{fallback_ids:?}");
    assert!(fallback_ids.contains(&fallback_c), "{fallback_ids:?}");
    assert!(
        fallback_ids
            .iter()
            .all(|id| last_launched(fallback_recent, id).is_null()),
        "a template without a finished job claims a launch time"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn overview_queue_lists_running_jobs_before_pending_ones() {
    let harness = TestApp::boot("overview-queue-order", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let other_team = create_glance_other_team(&app, &cookie).await;

    let insert_job = |id: &str, team: &str, status: &str, created: &str| {
        format!(
            "INSERT INTO jobs (
                id, team_id, name, tool, status, extra_vars, launched_by, trigger, created_at
             ) VALUES ('{id}', '{team}', '{id}', 'shell', '{status}', '{{}}', 'admin',
                       'manual', '{created}');"
        )
    };
    let mut sql = String::new();
    for index in 0..8 {
        sql.push_str(&insert_job(
            &format!("queue-pending-{index}"),
            &team,
            "pending",
            &format!("2026-01-01T00:00:0{index}Z"),
        ));
    }
    // The running job is older than every pending job, so only the status
    // grouping can keep it visible in a queue of eight.
    sql.push_str(&insert_job(
        "queue-running",
        &team,
        "running",
        "2025-12-31T23:00:00Z",
    ));
    sql.push_str(&insert_job(
        "queue-other-pending",
        &other_team,
        "pending",
        "2025-01-01T00:00:00Z",
    ));
    sql.push_str(&insert_job(
        "queue-other-running",
        &other_team,
        "running",
        "2025-01-01T00:00:00Z",
    ));
    harness.execute_sql(&sql).await;

    let (status, overview, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    let queue = &overview["glance"]["jobs"];
    assert_eq!(queue["running"], 1);
    assert_eq!(queue["pending"], 8);
    assert_eq!(queue["oldest_pending_at"], "2026-01-01T00:00:00Z");

    let items = queue["items"].as_array().expect("queue items");
    let ids: Vec<&str> = items
        .iter()
        .map(|item| item["id"].as_str().expect("job id"))
        .collect();
    assert_eq!(
        ids,
        vec![
            "queue-running",
            "queue-pending-0",
            "queue-pending-1",
            "queue-pending-2",
            "queue-pending-3",
            "queue-pending-4",
            "queue-pending-5",
            "queue-pending-6",
        ]
    );
    let statuses: Vec<&str> = items
        .iter()
        .map(|item| item["status"].as_str().expect("job status"))
        .collect();
    assert_eq!(
        statuses,
        vec![
            "running", "pending", "pending", "pending", "pending", "pending", "pending", "pending",
        ]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn overview_glance_survives_a_restart_with_an_empty_metrics_book() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-overview-restart-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let state = koreograf::boot(config(&dir, &Options::default())).unwrap();
    let app = koreograf::router(state.clone());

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
    let cookie = cookie.expect("admin cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();
    let other_team = create_glance_other_team(&app, &cookie).await;
    seed_glance_rows(&state, &team, &other_team);

    let (status, first, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let first_glance = first["glance"].clone();
    assert_eq!(first_glance["jobs"]["pending"], 2);
    assert_eq!(first_glance["hosts"]["failed"], 2);

    drop(app);
    drop(state);

    // The second process starts with an empty in-memory metrics book. Startup
    // reconciliation fails jobs and runs that no process owns any more, so put
    // the queue rows back as the durable rows a restarted system would have.
    // The overview reads them from the database, not from Metrics.
    let state = koreograf::boot(config(&dir, &Options::default())).unwrap();
    let app = koreograf::router(state.clone());
    {
        let db = state.db().expect("database");
        db.execute_batch(&format!(
            "CREATE TEMP TABLE glance_restore_jobs AS
             SELECT * FROM jobs WHERE id IN
                ('glance-pending-a', 'glance-pending-a2', 'glance-running-a', 'glance-running-b');
             UPDATE glance_restore_jobs
             SET status = 'pending', started_at = NULL, finished_at = NULL;
             DELETE FROM jobs WHERE id IN
                ('glance-pending-a', 'glance-pending-a2', 'glance-running-a', 'glance-running-b');
             INSERT INTO jobs SELECT * FROM glance_restore_jobs;
             UPDATE jobs SET status = 'running'
             WHERE id IN ('glance-running-a', 'glance-running-b');
             DROP TABLE glance_restore_jobs;
             CREATE TEMP TABLE glance_restore_runs AS
             SELECT * FROM workflow_jobs
             WHERE team_id = '{team}' AND id LIKE 'glance-run-running-%';
             UPDATE glance_restore_runs SET status = 'running', finished_at = NULL;
             DELETE FROM workflow_jobs
             WHERE team_id = '{team}' AND id LIKE 'glance-run-running-%';
             INSERT INTO workflow_jobs SELECT * FROM glance_restore_runs;
             DROP TABLE glance_restore_runs;"
        ))
        .unwrap();
    }
    let (status, _, cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("admin cookie after restart");
    let (status, second, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["glance"], first_glance);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn overview_glance_counts_finished_jobs_on_postgres() {
    let Some(mut harness) = TestApp::boot_postgres("overview-postgres", Options::default()).await
    else {
        return;
    };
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
    let cookie = cookie.expect("admin cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();
    let other_team = create_glance_other_team(&app, &cookie).await;

    let now = Timestamp::now();
    let stamp = |offset: SignedDuration| (now + offset).strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let insert = |id: &str, team: &str, status: &str, created: &str, finished: &str| {
        format!(
            "INSERT INTO jobs (
                id, team_id, name, tool, status, extra_vars, launched_by, trigger,
                started_at, finished_at, created_at
             ) VALUES ('{id}', '{team}', '{id}', 'shell', '{status}', '{{}}', 'admin',
                       'manual', '{finished}', '{finished}', '{created}');"
        )
    };
    let mut sql = String::new();
    for index in 0..2 {
        let at = stamp(SignedDuration::from_hours(-2 - index));
        sql.push_str(&insert(
            &format!("pg-success-{index}"),
            &team,
            "successful",
            &at,
            &at,
        ));
    }
    sql.push_str(&insert(
        "pg-failed-a",
        &team,
        "failed",
        &stamp(SignedDuration::from_hours(-5)),
        &stamp(SignedDuration::from_hours(-4)),
    ));
    sql.push_str(&insert(
        "pg-canceled-a",
        &team,
        "canceled",
        &stamp(SignedDuration::from_hours(-7)),
        &stamp(SignedDuration::from_hours(-6)),
    ));
    sql.push_str(&insert(
        "pg-failed-old-a",
        &team,
        "failed",
        &stamp(SignedDuration::from_hours(-48)),
        &stamp(SignedDuration::from_hours(-48)),
    ));
    sql.push_str(&insert(
        "pg-failed-b",
        &other_team,
        "failed",
        &stamp(SignedDuration::from_hours(-1)),
        &stamp(SignedDuration::from_hours(-1)),
    ));
    harness.execute_sql(&sql).await;

    let glance = |overview: &Value| overview["glance"]["jobs"].clone();
    let (status, first, _) = call(
        &harness.app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(glance(&first)["failed_24h"], 1);
    assert_eq!(glance(&first)["successful_24h"], 2);
    assert_eq!(glance(&first)["finished_24h"], 4);
    let failed: Vec<String> = glance(&first)["failed_items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(failed, vec!["pg-failed-a", "pg-canceled-a"]);
    assert_eq!(glance(&first)["failed_24h"], 1, "another team leaked in");

    harness.reboot();
    let (status, _, cookie) = call(
        &harness.app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("admin cookie after restart");
    let (status, second, _) = call(
        &harness.app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(glance(&second), glance(&first));
}

#[cfg(feature = "test-helpers")]
#[tokio::test(flavor = "multi_thread")]
async fn overview_host_glance_follows_the_latest_result() {
    let harness = TestApp::boot("host-glance-latest", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let now = Timestamp::now();
    let stamp = |offset: SignedDuration| (now + offset).strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let created = stamp(SignedDuration::ZERO);
    harness
        .execute_sql(&format!(
            "INSERT INTO inventories (id, team_id, name, body, created_at)
             VALUES ('glance-latest-inv', '{team}', 'Latest', '', '{created}')"
        ))
        .await;

    let record = |host: &str, result: &str, at: &str| {
        harness
            .state
            .record_host_result_for_test(
                "glance-latest-job",
                &team,
                Some("glance-latest-inv"),
                host,
                result,
                at,
            )
            .expect("host result");
    };
    let glance = |overview: &Value| overview["glance"]["hosts"].clone();

    record("web-1", "failed", &stamp(SignedDuration::from_hours(-2)));
    let (status, failed, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{failed}");
    assert_eq!(glance(&failed)["failed"], 1);
    assert_eq!(glance(&failed)["stale"], 0);
    assert_eq!(glance(&failed)["items"][0]["host"], "web-1");
    assert_eq!(glance(&failed)["items"][0]["result"], "failed");

    record("web-1", "ok", &stamp(SignedDuration::from_hours(-1)));
    let (status, recovered, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{recovered}");
    assert_eq!(glance(&recovered)["failed"], 0);
    assert_eq!(glance(&recovered)["stale"], 0);
    assert_eq!(glance(&recovered)["items"], json!([]));

    record(
        "web-1",
        "unreachable",
        &stamp(SignedDuration::from_hours(-3)),
    );
    let (status, older, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{older}");
    assert_eq!(glance(&older)["failed"], 0);
    assert_eq!(glance(&older)["items"], json!([]));
    assert_eq!(
        harness
            .sql_i64("SELECT COUNT(*) FROM host_results WHERE host = 'web-1'")
            .await,
        3
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_tools_call_the_http_api() {
    let harness = TestApp::boot("mcp", Options::default());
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

    let (status, projects, _) = call(
        &app,
        "GET",
        "/api/projects",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{projects}");
    let project_id = projects
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "Demo")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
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
        .unwrap()
        .iter()
        .find(|item| item["name"] == "Healthcheck")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        None,
        Some(json!({
            "username": "mcp-viewer",
            "display_name": "MCP viewer",
            "password": "viewer-pass",
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, _) = call(
        &app,
        "POST",
        &format!("/api/teams/{team}/members"),
        Some(&cookie),
        Some(&team),
        Some(json!({"username": "mcp-viewer", "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, viewer_me, viewer_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "mcp-viewer", "password": "viewer-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer_me}");
    let viewer_cookie = viewer_cookie.expect("viewer cookie");

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        None,
        Some(json!({
            "username": "mcp-operator",
            "display_name": "MCP operator",
            "password": "operator-pass",
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, _) = call(
        &app,
        "POST",
        &format!("/api/teams/{team}/members"),
        Some(&cookie),
        Some(&team),
        Some(json!({"username": "mcp-operator", "role": "operator"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, operator_me, operator_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "mcp-operator", "password": "operator-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{operator_me}");
    let operator_cookie = operator_cookie.expect("operator cookie");

    let (status, admin_token, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "mcp-admin"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let admin_secret = admin_token["secret"].as_str().unwrap().to_string();
    let (status, viewer_token, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&viewer_cookie),
        None,
        Some(json!({"name": "mcp-viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let viewer_secret = viewer_token["secret"].as_str().unwrap().to_string();
    let (status, operator_token, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&operator_cookie),
        None,
        Some(json!({"name": "mcp-operator"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let operator_secret = operator_token["secret"].as_str().unwrap().to_string();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let served = app.clone();
    let server = tokio::spawn(async move { axum::serve(listener, served).await.unwrap() });
    let url = format!("http://{address}");

    let client =
        koreograf::mcp::Client::new(url.clone(), admin_secret, Some(team.clone())).unwrap();
    assert_eq!(client.whoami(None).await.unwrap()["username"], "admin");
    assert_eq!(
        client.version(None).await.unwrap()["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert!(client
        .list_projects(None)
        .await
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["name"] == "Demo"));
    assert!(client.list_inventories(None).await.unwrap().is_array());
    assert!(client.list_credentials(None).await.unwrap().is_array());
    assert!(client
        .list_templates(None)
        .await
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["name"] == "Healthcheck"));
    assert!(client.list_workflows(None).await.unwrap().is_array());
    assert!(client.list_schedules(None).await.unwrap().is_array());
    let jobs = client
        .list_jobs(koreograf::mcp::JobQuery {
            limit: Some(5),
            status: Some("successful"),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(jobs["items"].is_array());

    let launched = client
        .launch_template(&template_id, serde_json::Map::new(), None)
        .await
        .unwrap();
    let job_id = launched["id"].as_str().unwrap().to_string();
    let mut final_job = Value::Null;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let job = client.get_job(&job_id, None).await.unwrap();
        if matches!(
            job["status"].as_str(),
            Some("successful" | "failed" | "canceled")
        ) {
            final_job = job;
            break;
        }
    }
    assert_eq!(final_job["status"], "successful", "job: {final_job}");
    let output = client.job_output(&job_id, None).await.unwrap();
    assert!(output.contains("healthcheck ok"), "{output}");
    let synced = client.sync_project(&project_id, None).await.unwrap();
    assert!(synced["path"].is_string(), "{synced}");

    let viewer =
        koreograf::mcp::Client::new(url, viewer_secret.clone(), Some(team.clone())).unwrap();
    let denied = viewer
        .launch_template(&template_id, serde_json::Map::new(), None)
        .await
        .unwrap_err();
    let (route_status, route_body) = call_bearer(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        &viewer_secret,
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(denied.status, Some(route_status.as_u16()));
    assert_eq!(denied.key, route_body["error"].as_str().unwrap());

    let session = mcp_session(&app, &operator_secret).await;
    let (status, bytes, _) = mcp_request(
        &app,
        Some(&operator_secret),
        Some(&session),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "launch_template",
                "arguments": {
                    "id": template_id,
                    "extra_vars": {"from_mcp_http": "yes"},
                    "team_id": team
                }
            }
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let message = sse_message(&bytes);
    assert_eq!(message["result"]["isError"], true, "{message}");
    assert!(
        message["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("prompt_on_launch_is_off"),
        "{message}"
    );

    let viewer_session = mcp_session(&app, &viewer_secret).await;
    let (status, bytes, _) = mcp_request(
        &app,
        Some(&viewer_secret),
        Some(&viewer_session),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "launch_template",
                "arguments": {"id": template_id, "extra_vars": {}, "team_id": team}
            }
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    assert!(
        sse_message(&bytes)
            .to_string()
            .contains("you_are_not_allowed_to_do_this"),
        "{}",
        String::from_utf8_lossy(&bytes)
    );

    let (status, bytes, _) = mcp_request(&app, None, None, mcp_initialize_body()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let refused: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(refused["error"], "sign_in_is_required");

    let (status, bytes, _) =
        mcp_request(&app, Some("koro_unknown"), None, mcp_initialize_body()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let refused: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(refused["error"], "sign_in_is_required");

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_read_only_tokens_use_read_tools_and_refuse_writes() {
    let harness = TestApp::boot("mcp-read-only", Options::default());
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
    let cookie = cookie.expect("admin cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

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
        .unwrap()
        .iter()
        .find(|item| item["name"] == "Healthcheck")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, read, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "mcp-read-only", "scope": "read"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{read}");
    assert_eq!(read["scope"], "read");
    let read_id = read["id"].as_str().unwrap().to_string();
    let read_secret = read["secret"].as_str().unwrap().to_string();

    let (status, bytes, _) =
        mcp_request(&app, Some(&read_secret), None, mcp_initialize_body()).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let session = mcp_session(&app, &read_secret).await;
    assert!(!session.is_empty());

    let (status, bytes, _) = mcp_request(
        &app,
        Some(&read_secret),
        Some(&session),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let listed = sse_message(&bytes);
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(names.contains(&"whoami"), "{listed}");
    assert!(names.contains(&"launch_template"), "{listed}");

    let (status, bytes, _) = mcp_request(
        &app,
        Some(&read_secret),
        Some(&session),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "whoami", "arguments": {"team_id": team}}
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let whoami = sse_message(&bytes);
    assert_eq!(whoami["result"]["isError"], false, "{whoami}");
    assert!(
        whoami["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("admin"),
        "{whoami}"
    );
    let used = harness
        .sql_text(&format!(
            "SELECT COALESCE(last_used_at, '') FROM api_tokens WHERE id = '{read_id}'"
        ))
        .await;
    assert_eq!(used.len(), 1);
    assert!(
        !used[0].is_empty(),
        "the accepted read tool did not touch the token"
    );

    let jobs_before = harness.sql_i64("SELECT COUNT(*) FROM jobs").await;
    let (status, bytes, _) = mcp_request(
        &app,
        Some(&read_secret),
        Some(&session),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "launch_template",
                "arguments": {"id": template_id, "extra_vars": {}, "team_id": team}
            }
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let refused = sse_message(&bytes);
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        refused["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("token_is_read_only"),
        "{refused}"
    );
    let jobs_after = harness.sql_i64("SELECT COUNT(*) FROM jobs").await;
    assert_eq!(jobs_after, jobs_before, "a refused MCP write started a job");
    let after = harness
        .sql_text(&format!(
            "SELECT COALESCE(last_used_at, '') FROM api_tokens WHERE id = '{read_id}'"
        ))
        .await;
    assert_eq!(after, used, "a refused read token updated last_used_at");

    let (status, bytes, _) =
        mcp_request(&app, Some("koro_unknown"), None, mcp_initialize_body()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let refused: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(refused["error"], "sign_in_is_required");

    let (status, expired, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "mcp-expired", "scope": "read"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{expired}");
    let expired_id = expired["id"].as_str().unwrap().to_string();
    let expired_secret = expired["secret"].as_str().unwrap().to_string();
    harness
        .execute_sql(&format!(
            "UPDATE api_tokens SET expires_at = '2000-01-01T00:00:00Z' WHERE id = '{expired_id}'"
        ))
        .await;
    let (status, bytes, _) =
        mcp_request(&app, Some(&expired_secret), None, mcp_initialize_body()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let refused: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(refused["error"], "token_expired");
    let untouched = harness
        .sql_i64(&format!(
            "SELECT COUNT(*) FROM api_tokens WHERE id = '{expired_id}' AND last_used_at IS NULL"
        ))
        .await;
    assert_eq!(untouched, 1, "an expired token updated last_used_at");

    let (status, _, _) = call_raw(
        &app,
        "POST",
        "/mcp",
        Some(&cookie),
        &[
            ("host", "localhost"),
            ("content-type", "application/json"),
            ("accept", "application/json, text/event-stream"),
        ],
        Some(mcp_initialize_body().to_string().into_bytes()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "a cookie alone opened an MCP session"
    );

    let (status, write, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "mcp-read-write", "scope": "write"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{write}");
    let write_secret = write["secret"].as_str().unwrap().to_string();
    let session = mcp_session(&app, &write_secret).await;
    assert!(!session.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_stdio_read_only_tokens_use_read_tools_and_refuse_writes() {
    use std::process::Stdio;

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::process::{ChildStdin, ChildStdout, Command};

    let harness = TestApp::boot("mcp-stdio-read-only", Options::default());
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
    let cookie = cookie.expect("admin cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();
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
        .unwrap()
        .iter()
        .find(|item| item["name"] == "Healthcheck")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, read, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "mcp-stdio-read-only", "scope": "read"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{read}");
    let read_secret = read["secret"].as_str().unwrap().to_string();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let served = app.clone();
    let server = tokio::spawn(async move { axum::serve(listener, served).await.unwrap() });

    let mut child = Command::new(env!("CARGO_BIN_EXE_koreograf"))
        .arg("mcp")
        .env("KOREOGRAF_URL", format!("http://{address}"))
        .env("KOREOGRAF_TOKEN", &read_secret)
        .env_remove("KOREOGRAF_TEAM_ID")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn koreograf mcp");
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();

    async fn send(stdin: &mut ChildStdin, message: Value) {
        let mut line = serde_json::to_vec(&message).unwrap();
        line.push(b'\n');
        stdin.write_all(&line).await.unwrap();
        stdin.flush().await.unwrap();
    }
    async fn receive(lines: &mut tokio::io::Lines<BufReader<ChildStdout>>, id: u64) -> Value {
        loop {
            let line = tokio::time::timeout(Duration::from_secs(20), lines.next_line())
                .await
                .expect("mcp stdio response timed out")
                .expect("mcp stdio read")
                .expect("mcp stdio closed");
            if let Ok(value) = serde_json::from_str::<Value>(&line) {
                if value["id"] == id {
                    return value;
                }
            }
        }
    }

    send(&mut stdin, mcp_initialize_body()).await;
    let initialized = receive(&mut lines, 1).await;
    assert!(initialized.get("result").is_some(), "{initialized}");
    send(
        &mut stdin,
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;

    send(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await;
    let listed = receive(&mut lines, 2).await;
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(names.contains(&"whoami"), "{listed}");
    assert!(names.contains(&"launch_template"), "{listed}");

    send(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "whoami", "arguments": {"team_id": team}}
        }),
    )
    .await;
    let whoami = receive(&mut lines, 3).await;
    assert_eq!(whoami["result"]["isError"], false, "{whoami}");
    assert!(
        whoami["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("admin"),
        "{whoami}"
    );

    let jobs_before = harness.sql_i64("SELECT COUNT(*) FROM jobs").await;
    send(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "launch_template",
                "arguments": {"id": template_id, "extra_vars": {}, "team_id": team}
            }
        }),
    )
    .await;
    let refused = receive(&mut lines, 4).await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        refused["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("token_is_read_only"),
        "{refused}"
    );
    let jobs_after = harness.sql_i64("SELECT COUNT(*) FROM jobs").await;
    assert_eq!(
        jobs_after, jobs_before,
        "a refused stdio write started a job"
    );

    let _ = child.kill().await;
    let _ = child.wait().await;
    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_http_routes_can_be_turned_off() {
    let dir = temp_dir("mcp-off");
    let mut cfg = config(&dir, &Options::default());
    cfg.mcp = false;
    let state = koreograf::boot(cfg).unwrap();
    let app = koreograf::router(state);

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
    let (status, me, _) = call(&app, "GET", "/api/me", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{me}");

    let (status, _, _) = mcp_request(&app, None, None, mcp_initialize_body()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_ldap_user_filter_is_rejected_and_keeps_the_saved_one() {
    let harness = TestApp::boot("settings-filter", Options::default());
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

    let body = |filter: &str| {
        json!({
            "ldap": {
                "url": "ldap://ldap.example.com",
                "mode": "ldap",
                "bind_dn": "cn=svc,dc=example,dc=com",
                "bind_password": "bind-secret",
                "user_base": "ou=users,dc=example,dc=com",
                "user_filter": filter
            },
            "proxy": {"url": ""},
            "runner": "local",
            "job_timeout_secs": 60
        })
    };

    let valid = "(&(objectClass=person)(uid={username}))";
    let (status, saved, _) = call(
        &app,
        "PUT",
        "/api/v1/settings",
        Some(&cookie),
        None,
        Some(body(valid)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["ldap"]["user_filter"], valid);

    let (status, rejected, _) = call(
        &app,
        "PUT",
        "/api/v1/settings",
        Some(&cookie),
        None,
        Some(body("(uid={username}")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "the_ldap_filter_is_invalid");
    assert_eq!(rejected["vars"]["field"], "ldap_user_filter");

    let (status, current, _) =
        call(&app, "GET", "/api/v1/settings", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{current}");
    assert_eq!(current["ldap"]["user_filter"], valid);

    let _ = std::fs::remove_dir_all(&dir);
}
