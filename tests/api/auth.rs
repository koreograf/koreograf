use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use koreograf::{CookieSecure, LocalJobs};
use serde_json::{json, Value};

use crate::common::{
    call_bearer_team as call_bearer, call_cookie as call, call_raw_headers as call_raw,
};

use crate::common::*;

#[tokio::test(flavor = "multi_thread")]
async fn session_cookie_secure_follows_the_setting_and_the_proxy() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-cookie-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let login = br#"{"username":"admin","password":"test-admin-pass"}"#.to_vec();

    let state = koreograf::boot(config(&dir, &Options::default())).unwrap();
    let app = koreograf::router(state);
    let (status, _, headers) = call_raw(
        &app,
        "POST",
        "/api/login",
        None,
        &[
            ("content-type", "application/json"),
            ("x-forwarded-proto", "https"),
        ],
        Some(login.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let set_cookie = headers["set-cookie"].to_str().unwrap();
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
    assert!(!set_cookie.contains("Secure"), "{set_cookie}");
    drop(app);

    let mut forced = config(&dir, &Options::default());
    forced.cookie_secure = CookieSecure::True;
    let state = koreograf::boot(forced).unwrap();
    let app = koreograf::router(state);
    let (status, _, headers) = call_raw(
        &app,
        "POST",
        "/api/login",
        None,
        &[("content-type", "application/json")],
        Some(login.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let set_cookie = headers["set-cookie"].to_str().unwrap().to_string();
    assert!(set_cookie.ends_with("; Secure"), "{set_cookie}");
    let session = set_cookie.split(';').next().unwrap();
    let (status, _, headers) =
        call_raw(&app, "POST", "/api/logout", Some(session), &[], None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let cleared = headers["set-cookie"].to_str().unwrap();
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
    assert!(cleared.ends_with("; Secure"), "{cleared}");
    drop(app);

    let mut automatic = config(&dir, &Options::default());
    automatic.trusted_proxy = true;
    let state = koreograf::boot(automatic).unwrap();
    let app = koreograf::router(state);
    let (status, _, headers) = call_raw(
        &app,
        "POST",
        "/api/login",
        None,
        &[
            ("content-type", "application/json"),
            ("x-forwarded-proto", "https"),
        ],
        Some(login.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers["set-cookie"]
        .to_str()
        .unwrap()
        .ends_with("; Secure"));
    let (status, _, headers) = call_raw(
        &app,
        "POST",
        "/api/login",
        None,
        &[("content-type", "application/json")],
        Some(login),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!headers["set-cookie"].to_str().unwrap().contains("Secure"));
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn admin_can_list_and_update_users() {
    let harness = TestApp::boot("users", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

    let (status, _, _) = call(&app, "GET", "/js/main.js", None, None, None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, denied, _) = call(&app, "GET", "/api/users", None, None, None).await;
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
    let cookie = cookie.expect("session cookie");
    let admin_id = me["id"].as_str().unwrap().to_string();
    let admin_name = me["display_name"].as_str().unwrap().to_string();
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
    let ada_id = created["id"].as_str().unwrap().to_string();
    assert!(created.get("password_hash").is_none());

    let (status, duplicate, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "Ada",
            "display_name": "Noch Ada",
            "password": "ada-secret-1",
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{duplicate}");
    assert_eq!(duplicate["error"], "that_username_is_already_used");

    let (status, member, _) = call(
        &app,
        "POST",
        &format!("/api/teams/{team}/members"),
        Some(&cookie),
        Some(&team),
        Some(json!({"username": "ada", "role": "operator"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{member}");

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
    let (status, forbidden, _) = call(
        &app,
        "GET",
        "/api/users",
        Some(&ada_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{forbidden}");

    let (status, users, _) = call(&app, "GET", "/api/users", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{users}");
    let names: Vec<_> = users
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["username"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"admin"), "{users}");
    assert!(names.contains(&"ada"), "{users}");
    assert!(users
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item.get("password_hash").is_none()));

    let (status, detail, _) = call(
        &app,
        "GET",
        &format!("/api/users/{ada_id}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["memberships"][0]["role"], "operator");
    assert_eq!(detail["memberships"][0]["source"], "manual");
    assert!(detail.get("password_hash").is_none());

    let (status, promoted, _) = call(
        &app,
        "POST",
        &format!("/api/teams/{team}/members"),
        Some(&cookie),
        Some(&team),
        Some(json!({"username": "ada", "role": "owner"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{promoted}");
    let (status, detail, _) = call(
        &app,
        "GET",
        &format!("/api/users/{ada_id}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["memberships"][0]["role"], "owner");

    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/users/{ada_id}"),
        Some(&cookie),
        None,
        Some(json!({
            "display_name": "Ada L.",
            "is_admin": false,
            "disabled": false,
            "password": "ada-secret-2"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["display_name"], "Ada L.");
    assert!(updated.get("password_hash").is_none());

    let (status, old_login, _) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "ada", "password": "ada-secret-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{old_login}");
    let (status, stale, _) = call(&app, "GET", "/api/me", Some(&ada_cookie), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{stale}");

    let (status, fresh, fresh_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "ada", "password": "ada-secret-2"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{fresh}");
    let fresh_cookie = fresh_cookie.expect("new ada session");

    let (status, disabled, _) = call(
        &app,
        "PUT",
        &format!("/api/users/{ada_id}"),
        Some(&cookie),
        None,
        Some(json!({
            "display_name": "Ada L.",
            "is_admin": false,
            "disabled": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{disabled}");
    assert_eq!(disabled["disabled"], true);
    let (status, blocked, _) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "ada", "password": "ada-secret-2"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{blocked}");
    assert_eq!(blocked["error"], "invalid_username_or_password");
    let (status, ended, _) = call(&app, "GET", "/api/me", Some(&fresh_cookie), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{ended}");

    let (status, enabled, _) = call(
        &app,
        "PUT",
        &format!("/api/users/{ada_id}"),
        Some(&cookie),
        None,
        Some(json!({
            "display_name": "Ada L.",
            "is_admin": false,
            "disabled": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enabled}");
    let (status, back, _) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "ada", "password": "ada-secret-2"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{back}");

    let (status, self_off, _) = call(
        &app,
        "PUT",
        &format!("/api/users/{admin_id}"),
        Some(&cookie),
        None,
        Some(json!({
            "display_name": admin_name,
            "is_admin": true,
            "disabled": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{self_off}");
    assert_eq!(self_off["error"], "you_cannot_disable_your_own_account");
    let (status, demote, _) = call(
        &app,
        "PUT",
        &format!("/api/users/{admin_id}"),
        Some(&cookie),
        None,
        Some(json!({
            "display_name": admin_name,
            "is_admin": false,
            "disabled": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{demote}");
    assert_eq!(demote["error"], "the_last_administrator_stays");

    let (status, own, _) = call(
        &app,
        "PUT",
        &format!("/api/users/{admin_id}"),
        Some(&cookie),
        None,
        Some(json!({
            "display_name": admin_name,
            "is_admin": true,
            "disabled": false,
            "password": "admin-kept-session"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{own}");
    assert!(own.get("password_hash").is_none());
    let (status, still, _) = call(&app, "GET", "/api/me", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{still}");

    let (status, self_delete, _) = call(
        &app,
        "DELETE",
        &format!("/api/users/{admin_id}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{self_delete}");
    assert_eq!(self_delete["error"], "you_cannot_delete_your_own_account");

    let (status, removed, _) = call(
        &app,
        "DELETE",
        &format!("/api/users/{ada_id}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{removed}");
    let (status, missing, _) = call(
        &app,
        "GET",
        &format!("/api/users/{ada_id}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn signed_in_user_can_read_their_own_account() {
    let harness = TestApp::boot("account", Options::default());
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
    assert_eq!(me["auth_source"], "local");
    assert!(me["email"].is_null());
    assert_eq!(me["memberships"][0]["role"], "owner");
    assert_eq!(me["memberships"][0]["organization_name"], "Plattform");
    assert!(me.get("password_hash").is_none());

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "nia",
            "display_name": "Nia",
            "password": "nia-secret-1",
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (status, _member, _) = call(
        &app,
        "POST",
        &format!("/api/teams/{team}/members"),
        Some(&cookie),
        Some(&team),
        Some(json!({"username": "nia", "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, nia, nia_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "nia", "password": "nia-secret-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{nia}");
    let nia_cookie = nia_cookie.expect("nia session");
    assert_eq!(nia["auth_source"], "local");
    assert_eq!(nia["memberships"][0]["role"], "viewer");
    assert_eq!(nia["memberships"][0]["source"], "manual");
    assert_eq!(nia["memberships"][0]["team_name"], "Plattform");
    assert_eq!(nia["memberships"][0]["organization_name"], "Plattform");
    let (status, forbidden, _) =
        call(&app, "GET", "/api/users", Some(&nia_cookie), None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{forbidden}");

    expect_unknown_field(
        &app,
        "PUT",
        "/api/me",
        Some(&nia_cookie),
        None,
        &json!({
            "display_name": "Nia Klein",
            "email": "nia@example.com",
            "is_admin": true
        }),
        "is_admin",
    )
    .await;
    let (status, saved, _) = call(
        &app,
        "PUT",
        "/api/me",
        Some(&nia_cookie),
        None,
        Some(json!({
            "display_name": "Nia Klein",
            "email": "nia@example.com"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["display_name"], "Nia Klein");
    assert_eq!(saved["email"], "nia@example.com");
    assert_eq!(saved["is_admin"], false);

    let (status, broken, _) = call(
        &app,
        "PUT",
        "/api/me",
        Some(&nia_cookie),
        None,
        Some(json!({"display_name": "Nia Klein", "email": "keine"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{broken}");
    assert_eq!(broken["error"], "email_is_invalid");

    let (status, changed, _) = call(
        &app,
        "PUT",
        "/api/me",
        Some(&nia_cookie),
        None,
        Some(json!({
            "display_name": "Nia Klein",
            "email": "nia@example.com",
            "password": "nia-secret-2",
            "current_password": "nia-secret-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert!(changed.get("password_hash").is_none());
    let (status, still, _) = call(&app, "GET", "/api/me", Some(&nia_cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{still}");
    assert_eq!(still["email"], "nia@example.com");
    let (status, old_login, _) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "nia", "password": "nia-secret-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{old_login}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_sign_in_uses_one_message_and_keeps_the_username() {
    let harness = TestApp::boot("signin", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

    let (status, _, _) = call(&app, "GET", "/js/main.js", None, None, None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, missing, _) = call(&app, "GET", "/api/me", None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{missing}");
    assert_eq!(missing["error"], "sign_in_is_required");

    for (name, password) in [
        ("admin", "wrong-password"),
        ("nobody", "wrong-password"),
        ("admin", ""),
    ] {
        let (status, rejected, _) = call(
            &app,
            "POST",
            "/api/login",
            None,
            None,
            Some(json!({ "username": name, "password": password })),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{name} {rejected}");
        assert_eq!(rejected["error"], "invalid_username_or_password", "{name}");
    }

    let (status, me, _) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_with_an_old_password_hash_rehashes_it() {
    let harness = TestApp::boot("signin-rehash", Options::default());
    let app = harness.app.clone();
    harness
        .execute_sql(
            "UPDATE users SET password_hash = \
             'pbkdf2$120000$fb993fd3e9827ddba933bab117533724$0d8f2ae7617b9699c0a92895332bbf53078e2e5f69c342e9ae328a0eb26cf34d' \
             WHERE username = 'admin'",
        )
        .await;
    let (status, me, cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({
            "username": "admin",
            "password": "koreograf-fixture-password",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert!(cookie.is_some());
    let stored = harness
        .sql_text("SELECT password_hash FROM users WHERE username = 'admin'")
        .await;
    assert!(
        stored[0].starts_with("pbkdf2$600000$"),
        "the old hash was not rehashed: {}",
        stored[0]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn api_tokens_authenticate_and_revoke() {
    let harness = TestApp::boot_sqlite("tokens", Options::default());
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

    let (status, viewer, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "viewer",
            "display_name": "Viewer",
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
            "username": "operator",
            "display_name": "Operator",
            "password": "operator-pass",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{operator}");
    let operator_id = operator["id"].as_str().unwrap().to_string();
    for (username, role) in [("viewer", "viewer"), ("operator", "operator")] {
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
        Some(json!({"username": "viewer", "password": "viewer-pass"})),
    )
    .await;
    let viewer_cookie = viewer_cookie.expect("viewer cookie");
    let (_, _, operator_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "operator", "password": "operator-pass"})),
    )
    .await;
    let operator_cookie = operator_cookie.expect("operator cookie");

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Token job",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();

    let (status, blank, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&viewer_cookie),
        None,
        Some(json!({"name": "  "})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(blank["error"], "name_is_missing_or_too_long");
    let (status, long, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&viewer_cookie),
        None,
        Some(json!({"name": "a".repeat(121)})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(long["error"], "name_is_missing_or_too_long");

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&viewer_cookie),
        None,
        Some(json!({"name": "viewer-tool"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(created["name"], "viewer-tool");
    let viewer_secret = created["secret"].as_str().unwrap().to_string();
    let viewer_token_id = created["id"].as_str().unwrap().to_string();
    assert!(viewer_secret.starts_with("koro_"));
    assert!(created["prefix"]
        .as_str()
        .is_some_and(|prefix| prefix.starts_with("koro_")));

    let (status, admin_tokens, _) =
        call(&app, "GET", "/api/me/tokens", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!admin_tokens.to_string().contains(&viewer_token_id));

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/me/tokens",
        Some(&viewer_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let list = listed.as_array().unwrap();
    assert!(list.iter().any(|item| item["id"] == viewer_token_id));
    for item in list {
        assert!(item.get("secret").is_none());
        assert!(item.get("token_hash").is_none());
        assert!(item.get("prefix").is_some());
        assert!(item.get("created_at").is_some());
    }
    assert!(!listed.to_string().contains(&viewer_secret));

    let (status, bearer_me) = call_bearer(&app, "GET", "/api/me", &viewer_secret, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bearer_me["username"], "viewer");
    assert!(!bearer_me.to_string().contains(&viewer_secret));
    assert!(bearer_me.get("tokens").is_none());
    let (status, bearer_tokens) =
        call_bearer(&app, "GET", "/api/me/tokens", &viewer_secret, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!bearer_tokens.to_string().contains(&viewer_secret));
    let (status, team_templates) = call_bearer(
        &app,
        "GET",
        "/api/templates",
        &viewer_secret,
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{team_templates}");
    let (status, missing_team) =
        call_bearer(&app, "GET", "/api/templates", &viewer_secret, None, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(missing_team["error"], "x_team_id_is_missing");

    let (status, bytes, _) = call_raw(
        &app,
        "GET",
        "/api/me",
        Some(&viewer_cookie),
        &[("authorization", "Bearer koro_bad")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let rejected: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(rejected["error"], "sign_in_is_required");
    let (status, bytes, _) = call_raw(
        &app,
        "GET",
        "/api/me",
        Some(&cookie),
        &[("authorization", &format!("Bearer {viewer_secret}"))],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let wins: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wins["username"], "viewer");

    let (status, denied) = call_bearer(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        &viewer_secret,
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(denied["error"], "you_are_not_allowed_to_do_this");

    let (status, operator_token, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&operator_cookie),
        None,
        Some(json!({"name": "operator-tool"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let operator_secret = operator_token["secret"].as_str().unwrap().to_string();
    let operator_token_id = operator_token["id"].as_str().unwrap().to_string();
    let (status, launched) = call_bearer(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        &operator_secret,
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");

    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/me/tokens/{viewer_token_id}"),
        Some(&viewer_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, revoked) = call_bearer(&app, "GET", "/api/me", &viewer_secret, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(revoked["error"], "sign_in_is_required");
    let (status, still_signed_in, _) =
        call(&app, "GET", "/api/me", Some(&viewer_cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{still_signed_in}");

    let (status, not_found, _) = call(
        &app,
        "DELETE",
        &format!("/api/me/tokens/{operator_token_id}"),
        Some(&viewer_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(not_found["error"], "not_found");
    let (status, unknown) = call_bearer(&app, "GET", "/api/me", "koro_unknown", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(unknown["error"], "sign_in_is_required");
    let truncated = &operator_secret[..operator_secret.len() - 4];
    let (status, shortened) = call_bearer(&app, "GET", "/api/me", truncated, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(shortened["error"], "sign_in_is_required");

    let (status, _, _) = call(
        &app,
        "PUT",
        &format!("/api/users/{operator_id}"),
        Some(&cookie),
        None,
        Some(json!({
            "display_name": "Operator",
            "is_admin": false,
            "disabled": true,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, disabled) =
        call_bearer(&app, "GET", "/api/me", &operator_secret, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(disabled["error"], "sign_in_is_required");
    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/users/{operator_id}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    {
        let db = state.db().unwrap();
        let left: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM api_tokens WHERE user_id = ?1",
                [&operator_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn api_token_follows_the_local_runner_rule() {
    let dir = temp_dir("token-local");
    let mut cfg = config(&dir, &Options::default());
    cfg.local_jobs = LocalJobs::Admins;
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
    let cookie = cookie.expect("admin cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "operator",
            "display_name": "Operator",
            "password": "operator-pass",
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
        Some(json!({"username": "operator", "role": "operator"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, _, operator_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "operator", "password": "operator-pass"})),
    )
    .await;
    let operator_cookie = operator_cookie.expect("operator cookie");

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Local token job",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();

    let (status, admin_token, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "admin-tool"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let admin_secret = admin_token["secret"].as_str().unwrap().to_string();
    let (status, operator_token, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&operator_cookie),
        None,
        Some(json!({"name": "operator-tool"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let operator_secret = operator_token["secret"].as_str().unwrap().to_string();

    let (status, refused) = call_bearer(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        &operator_secret,
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "local_runs_are_limited_to_administrators");
    let (status, launched) = call_bearer(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        &admin_secret,
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn session_endpoints_return_the_documented_shape() {
    let harness = TestApp::boot("session-shape", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

    let (status, login, cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{login}");
    let cookie = cookie.expect("session cookie");
    let admin_id = login["id"].clone();
    let team_id = login["teams"][0]["id"].clone();
    let org_id = login["teams"][0]["organization_id"].clone();
    assert!(admin_id.is_string());
    assert!(team_id.is_string());
    assert!(org_id.is_string());
    let profile = json!({
        "auth_source": "local",
        "display_name": "Administrator",
        "email": null,
        "id": admin_id.clone(),
        "is_admin": true,
        "memberships": [{
            "organization_id": org_id.clone(),
            "organization_name": "Plattform",
            "role": "owner",
            "source": "manual",
            "team_id": team_id.clone(),
            "team_name": "Plattform"
        }],
        "teams": [{
            "description": "Sample team. An LDAP group can later use this group name.",
            "id": team_id.clone(),
            "ldap_group": null,
            "name": "Plattform",
            "organization_id": org_id.clone(),
            "organization_name": "Plattform",
            "role": "owner"
        }],
        "username": "admin"
    });
    assert_eq!(login, profile);

    let (status, me, _) = call(&app, "GET", "/api/v1/me", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!(me, profile);

    let (status, saved, _) = call(
        &app,
        "PUT",
        "/api/v1/me",
        Some(&cookie),
        None,
        Some(json!({"display_name": "Administrator", "email": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved, profile);

    let (status, token, _) = call(
        &app,
        "POST",
        "/api/v1/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "shape"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{token}");
    let token_id = token["id"].clone();
    assert!(token_id.is_string());
    assert!(token["created_at"].is_string());
    assert!(token["expires_at"].is_string());
    assert!(token["prefix"].is_string());
    assert!(token["scope"].is_string());
    assert!(token["secret"].is_string());
    assert_eq!(
        token,
        json!({
            "created_at": token["created_at"].clone(),
            "expires_at": token["expires_at"].clone(),
            "id": token_id.clone(),
            "last_used_at": null,
            "name": "shape",
            "prefix": token["prefix"].clone(),
            "scope": "write",
            "secret": token["secret"].clone()
        })
    );

    let (status, tokens, _) =
        call(&app, "GET", "/api/v1/me/tokens", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{tokens}");
    assert_eq!(
        tokens,
        json!([{
            "created_at": token["created_at"].clone(),
            "expires_at": token["expires_at"].clone(),
            "expired": false,
            "id": token_id.clone(),
            "last_used_at": null,
            "name": "shape",
            "prefix": token["prefix"].clone(),
            "scope": "write"
        }])
    );

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/v1/users",
        Some(&cookie),
        None,
        Some(json!({
            "username": "shape",
            "display_name": "Shape User",
            "password": "shape-secret-1",
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let user_id = created["id"].clone();
    let created_at = created["created_at"].clone();
    assert!(user_id.is_string());
    assert!(created_at.is_string());
    let account = json!({
        "auth_source": "local",
        "created_at": created_at.clone(),
        "disabled": false,
        "display_name": "Shape User",
        "email": null,
        "id": user_id.clone(),
        "is_admin": false,
        "team_count": 0,
        "username": "shape"
    });
    assert_eq!(created, account);

    let (status, users, _) = call(&app, "GET", "/api/v1/users", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{users}");
    assert_eq!(
        users,
        json!([
            {
                "auth_source": "local",
                "created_at": users[0]["created_at"].clone(),
                "disabled": false,
                "display_name": "Administrator",
                "email": null,
                "id": admin_id.clone(),
                "is_admin": true,
                "team_count": 1,
                "username": "admin"
            },
            account.clone()
        ])
    );

    let (status, detail, _) = call(
        &app,
        "GET",
        &format!(
            "/api/v1/users/{}",
            user_id.as_str().expect("user id is a string")
        ),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(
        detail,
        json!({
            "auth_source": "local",
            "created_at": created_at.clone(),
            "disabled": false,
            "display_name": "Shape User",
            "email": null,
            "id": user_id.clone(),
            "is_admin": false,
            "memberships": [],
            "team_count": 0,
            "username": "shape"
        })
    );

    let team = team_id.as_str().expect("team id is a string");
    let (status, _, _) = call(
        &app,
        "POST",
        &format!("/api/v1/teams/{team}/members"),
        Some(&cookie),
        Some(team),
        Some(json!({"username": "shape", "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, detail, _) = call(
        &app,
        "GET",
        &format!("/api/v1/users/{}", user_id.as_str().unwrap()),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(
        detail,
        json!({
            "auth_source": "local",
            "created_at": created_at.clone(),
            "disabled": false,
            "display_name": "Shape User",
            "email": null,
            "id": user_id.clone(),
            "is_admin": false,
            "memberships": [{
                "organization_id": org_id.clone(),
                "organization_name": "Plattform",
                "role": "viewer",
                "source": "manual",
                "team_id": team_id.clone(),
                "team_name": "Plattform"
            }],
            "team_count": 1,
            "username": "shape"
        })
    );

    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/users/{}", user_id.as_str().unwrap()),
        Some(&cookie),
        None,
        Some(json!({
            "display_name": "Shape User 2",
            "is_admin": false,
            "disabled": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(
        updated,
        json!({
            "auth_source": "local",
            "created_at": created_at,
            "disabled": false,
            "display_name": "Shape User 2",
            "email": null,
            "id": user_id.clone(),
            "is_admin": false,
            "memberships": [{
                "organization_id": org_id,
                "organization_name": "Plattform",
                "role": "viewer",
                "source": "manual",
                "team_id": team_id,
                "team_name": "Plattform"
            }],
            "team_count": 1,
            "username": "shape"
        })
    );

    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/v1/me/tokens/{}", token_id.as_str().unwrap()),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/v1/users/{}", user_id.as_str().unwrap()),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let _ = std::fs::remove_dir_all(&dir);
}

fn token_seconds(created_at: &str, expires_at: &str) -> i64 {
    let created: jiff::Timestamp = created_at.parse().expect("created_at");
    let expires: jiff::Timestamp = expires_at.parse().expect("expires_at");
    expires.duration_since(created).as_secs()
}

#[tokio::test(flavor = "multi_thread")]
async fn read_only_api_tokens_cannot_write() {
    let harness = TestApp::boot_sqlite("token-scope", Options::default());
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

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Read token job",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();

    let (status, read, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "read-only", "scope": "read"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{read}");
    assert_eq!(read["scope"], "read");
    let read_id = read["id"].as_str().unwrap().to_string();
    let read_secret = read["secret"].as_str().unwrap().to_string();

    let (status, launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");
    let relaunch_id = launched["id"].as_str().unwrap().to_string();
    let finished = wait_for_job(&app, &cookie, &team, &relaunch_id).await;
    assert_eq!(finished["status"], "successful", "{finished}");
    let (status, denied) = call_bearer(
        &app,
        "POST",
        &format!("/api/jobs/{relaunch_id}/relaunch"),
        &read_secret,
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(denied["error"], "token_is_read_only");

    for suffix in crate::route_table::protected_read_paths() {
        let (status, denied) = call_bearer(
            &app,
            "GET",
            &format!("/api{suffix}"),
            &read_secret,
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{suffix}: {denied}");
        assert_eq!(denied["error"], "token_is_read_only", "{suffix}");
    }

    let (status, denied) = call_bearer(
        &app,
        "POST",
        "/api/templates",
        &read_secret,
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(denied["error"], "token_is_read_only");
    let (status, denied) = call_bearer(
        &app,
        "PUT",
        &format!("/api/templates/{template_id}"),
        &read_secret,
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(denied["error"], "token_is_read_only");
    let (status, denied) = call_bearer(
        &app,
        "DELETE",
        &format!("/api/templates/{template_id}"),
        &read_secret,
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(denied["error"], "token_is_read_only");
    let untouched = harness
        .sql_i64(&format!(
            "SELECT COUNT(*) FROM api_tokens WHERE id = '{read_id}' AND last_used_at IS NULL"
        ))
        .await;
    assert_eq!(untouched, 1, "a rejected read token updated last_used_at");

    wait_for_job(&app, &cookie, &team, &relaunch_id).await;
    let mut templates = json!(null);
    let mut used = Vec::new();
    for _ in 0..20 {
        let (status, body) = call_bearer(
            &app,
            "GET",
            "/api/templates",
            &read_secret,
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        templates = body;
        used = harness
            .sql_text(&format!(
                "SELECT COALESCE(last_used_at, '') FROM api_tokens WHERE id = '{read_id}'"
            ))
            .await;
        if used.len() == 1 && !used[0].is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(templates
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item["id"] == template_id)));
    assert_eq!(used.len(), 1);
    assert!(
        !used[0].is_empty(),
        "the accepted GET did not touch the token"
    );

    let (status, denied) = call_bearer(
        &app,
        "POST",
        "/api/templates",
        &read_secret,
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(denied["error"], "token_is_read_only");
    let after = harness
        .sql_text(&format!(
            "SELECT COALESCE(last_used_at, '') FROM api_tokens WHERE id = '{read_id}'"
        ))
        .await;
    assert_eq!(after, used, "a rejected read token updated last_used_at");

    let (status, listed) =
        call_bearer(&app, "GET", "/api/me/tokens", &read_secret, None, None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let row = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == read_id.as_str())
        .unwrap();
    assert_eq!(row["scope"], "read");

    let (status, write, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "read-write", "scope": "write"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{write}");
    assert_eq!(write["scope"], "write");
    let write_secret = write["secret"].as_str().unwrap().to_string();
    let (status, created) = call_bearer(
        &app,
        "POST",
        "/api/templates",
        &write_secret,
        Some(&team),
        Some(json!({
            "name": "Write token job",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let created_id = created["id"].as_str().unwrap().to_string();
    let (status, _) = call_bearer(
        &app,
        "DELETE",
        &format!("/api/templates/{created_id}"),
        &write_secret,
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, defaulted, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "default-scope"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{defaulted}");
    assert_eq!(defaulted["scope"], "write");
    let default_secret = defaulted["secret"].as_str().unwrap().to_string();
    let (status, created) = call_bearer(
        &app,
        "POST",
        "/api/templates",
        &default_secret,
        Some(&team),
        Some(json!({
            "name": "Default scope job",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    let (status, invalid, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "invalid-scope", "scope": "admin"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
    assert_eq!(invalid["error"], "token_scope_is_read_or_write");

    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "session cookie auth changed"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn api_tokens_expire_after_a_bounded_lifetime() {
    let harness = TestApp::boot("token-expiry", Options::default());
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

    let (status, defaulted, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "default-lifetime"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{defaulted}");
    let defaulted_id = defaulted["id"].as_str().unwrap().to_string();
    let default_created = defaulted["created_at"].as_str().unwrap().to_string();
    let default_expiry = defaulted["expires_at"].as_str().unwrap().to_string();
    let default_secs = token_seconds(&default_created, &default_expiry);
    assert!(
        (89 * 86_400..=90 * 86_400 + 5).contains(&default_secs),
        "the default lifetime is not 90 days: {default_secs} seconds"
    );

    let (status, one_day, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "one-day", "expires_in_days": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{one_day}");
    let one_day_id = one_day["id"].as_str().unwrap().to_string();
    let one_day_secret = one_day["secret"].as_str().unwrap().to_string();
    let one_day_secs = token_seconds(
        one_day["created_at"].as_str().unwrap(),
        one_day["expires_at"].as_str().unwrap(),
    );
    assert!(
        (86_400 - 5..=86_400 + 5).contains(&one_day_secs),
        "the one-day lifetime is wrong: {one_day_secs} seconds"
    );

    let (status, zero, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "zero-lifetime", "expires_in_days": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{zero}");
    assert!(zero["expires_at"].is_null(), "{zero}");
    let zero_secret = zero["secret"].as_str().unwrap().to_string();

    let (status, explicit_null, _) = call(
        &app,
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "null-lifetime", "expires_in_days": null})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{explicit_null}");
    assert!(explicit_null["expires_at"].is_null(), "{explicit_null}");

    for days in [3651, -1] {
        let (status, rejected, _) = call(
            &app,
            "POST",
            "/api/me/tokens",
            Some(&cookie),
            None,
            Some(json!({"name": "out-of-range", "expires_in_days": days})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{days}: {rejected}");
        assert_eq!(rejected["error"], "token_lifetime_out_of_range", "{days}");
    }

    let (status, listed, _) = call(&app, "GET", "/api/me/tokens", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let find = |id: &str| {
        listed
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap()
    };
    let defaulted_row = find(&defaulted_id);
    assert_eq!(defaulted_row["expires_at"], default_expiry);
    assert_eq!(defaulted_row["expired"], false);
    let zero_row = find(zero["id"].as_str().unwrap());
    assert!(zero_row["expires_at"].is_null());
    assert_eq!(zero_row["expired"], false);

    let (status, bearer_me) = call_bearer(&app, "GET", "/api/me", &zero_secret, None, None).await;
    assert_eq!(status, StatusCode::OK, "{bearer_me}");

    harness
        .execute_sql(&format!(
            "UPDATE api_tokens SET expires_at = '2000-01-01T00:00:00Z' WHERE id = '{one_day_id}'"
        ))
        .await;
    let unchanged = harness
        .sql_i64(&format!(
            "SELECT COUNT(*) FROM api_tokens WHERE id = '{one_day_id}' AND last_used_at IS NULL"
        ))
        .await;
    assert_eq!(unchanged, 1, "the expired token already has a last use");

    let (status, expired) = call_bearer(&app, "GET", "/api/me", &one_day_secret, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{expired}");
    assert_eq!(expired["error"], "token_expired");
    let (status, denied_team) = call_bearer(
        &app,
        "GET",
        "/api/templates",
        &one_day_secret,
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{denied_team}");
    assert_eq!(denied_team["error"], "token_expired");
    let (status, denied_admin) =
        call_bearer(&app, "GET", "/api/users", &one_day_secret, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{denied_admin}");
    assert_eq!(denied_admin["error"], "token_expired");
    let unchanged = harness
        .sql_i64(&format!(
            "SELECT COUNT(*) FROM api_tokens WHERE id = '{one_day_id}' AND last_used_at IS NULL"
        ))
        .await;
    assert_eq!(
        unchanged, 1,
        "a rejected expired token updated last_used_at"
    );

    let (status, listed, _) = call(&app, "GET", "/api/me/tokens", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let expired_row = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == one_day_id.as_str())
        .unwrap();
    assert_eq!(expired_row["expired"], true);
    assert_eq!(expired_row["expires_at"], "2000-01-01T00:00:00Z");
    assert!(!listed.to_string().contains(&one_day_secret));

    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/me/tokens/{one_day_id}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, revoked) = call_bearer(&app, "GET", "/api/me", &one_day_secret, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{revoked}");
    assert_eq!(revoked["error"], "sign_in_is_required");
    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/me/tokens/{one_day_id}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, still_working) =
        call_bearer(&app, "GET", "/api/me", &zero_secret, None, None).await;
    assert_eq!(status, StatusCode::OK, "{still_working}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn browser_sessions_list_current_flags_and_revoke_one_owner_at_a_time() {
    let harness = TestApp::boot("browser-sessions", Options::default());
    let app = harness.app.clone();
    let admin = json!({"username": "admin", "password": "test-admin-pass"});

    let (status, me, cookie_a) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(admin.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let cookie_a = cookie_a.expect("first admin cookie");
    let admin_id = me["id"].as_str().expect("admin id").to_string();

    let (status, _, cookie_b) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(admin.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie_b = cookie_b.expect("second admin cookie");
    assert_ne!(cookie_a, cookie_b);

    let stored = harness.sql_text("SELECT token FROM sessions").await;
    assert_eq!(stored.len(), 2, "{stored:?}");
    for token in &stored {
        assert_eq!(token.len(), 64, "{token}");
        for cookie in [&cookie_a, &cookie_b] {
            let presented = cookie.split('=').nth(1).expect("cookie token");
            assert_ne!(
                token, presented,
                "the cookie token was stored in plain text"
            );
        }
    }

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/v1/me/sessions",
        Some(&cookie_a),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let listed = listed.as_array().expect("session array").clone();
    assert_eq!(listed.len(), 2, "{listed:?}");
    for session in &listed {
        let mut keys = session
            .as_object()
            .expect("session object")
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "created_at",
                "current",
                "expires_at",
                "id",
                "last_seen_at",
                "source",
                "user_agent"
            ]
        );
        assert!(!session["created_at"].as_str().unwrap_or("").is_empty());
        assert!(!session["expires_at"].as_str().unwrap_or("").is_empty());
        assert!(session["last_seen_at"].is_string());
    }
    let serialized = serde_json::to_string(&listed).expect("json");
    for cookie in [&cookie_a, &cookie_b] {
        let token = cookie.split('=').nth(1).expect("cookie token");
        assert!(!serialized.contains(token), "the cookie token leaked");
    }
    let current = listed
        .iter()
        .find(|session| session["current"] == true)
        .expect("one current session");
    let current_id = current["id"].as_str().expect("current id").to_string();
    let other = listed
        .iter()
        .find(|session| session["current"] == false)
        .expect("one other session");
    let other_id = other["id"].as_str().expect("other id").to_string();
    assert_eq!(
        listed.iter().filter(|item| item["current"] == true).count(),
        1
    );

    harness
        .execute_sql(&format!(
            "UPDATE sessions SET last_seen_at = '2999-01-01T00:00:00Z' WHERE id = '{other_id}'"
        ))
        .await;
    harness
        .execute_sql(&format!(
            "UPDATE sessions SET last_seen_at = '2998-01-01T00:00:00Z' WHERE id = '{current_id}'"
        ))
        .await;
    // Future values keep the one-minute throttle from rewriting them in this
    // request, so the newest-activity order stays deterministic.
    let (status, ordered, _) = call(
        &app,
        "GET",
        "/api/v1/me/sessions",
        Some(&cookie_a),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ordered}");
    let ordered = ordered.as_array().expect("session array");
    assert_eq!(ordered[0]["id"], other_id.as_str());
    assert_eq!(ordered[0]["current"], false);
    assert_eq!(ordered[1]["id"], current_id.as_str());
    assert_eq!(ordered[1]["current"], true);

    harness
        .execute_sql(&format!(
            "INSERT INTO sessions (token, user_id, expires_at, id, created_at)
             VALUES ('expired-token', '{admin_id}', '2020-01-01T00:00:00Z',
                     'expired-session', '2020-01-01T00:00:00Z')"
        ))
        .await;
    let (status, without_expired, _) = call(
        &app,
        "GET",
        "/api/v1/me/sessions",
        Some(&cookie_a),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{without_expired}");
    let without_expired = without_expired.as_array().expect("session array");
    assert_eq!(without_expired.len(), 2, "{without_expired:?}");
    assert!(without_expired
        .iter()
        .all(|session| session["id"] != "expired-session"));

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/v1/users",
        Some(&cookie_a),
        None,
        Some(json!({
            "username": "session-other",
            "display_name": "Other Session",
            "password": "session-other-pass",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let other_user_id = created["id"].as_str().expect("user id").to_string();
    let (status, _, other_cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "session-other", "password": "session-other-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let other_cookie = other_cookie.expect("other user cookie");
    let (status, other_sessions, _) = call(
        &app,
        "GET",
        "/api/v1/me/sessions",
        Some(&other_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{other_sessions}");
    let foreign_id = other_sessions[0]["id"]
        .as_str()
        .expect("foreign session id");
    assert_eq!(other_sessions[0]["current"], true);
    let (status, foreign, _) = call(
        &app,
        "DELETE",
        &format!("/api/v1/me/sessions/{foreign_id}"),
        Some(&cookie_a),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{foreign}");
    let (status, still_signed_in, _) =
        call(&app, "GET", "/api/v1/me", Some(&other_cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{still_signed_in}");

    let reply = call_full(
        &app,
        "DELETE",
        &format!("/api/v1/me/sessions/{other_id}"),
        Some(&cookie_a),
        None,
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(
        reply.headers.get("set-cookie").is_none(),
        "revoking another session must not clear the caller cookie"
    );
    let (status, revoked, _) = call(&app, "GET", "/api/v1/me", Some(&cookie_b), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{revoked}");
    let (status, kept, _) = call(&app, "GET", "/api/v1/me", Some(&cookie_a), None, None).await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    let (status, remaining, _) = call(
        &app,
        "GET",
        "/api/v1/me/sessions",
        Some(&cookie_a),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{remaining}");
    let remaining = remaining.as_array().expect("session array");
    assert_eq!(remaining.len(), 1, "{remaining:?}");
    assert_eq!(remaining[0]["id"], current_id.as_str());
    assert_eq!(remaining[0]["current"], true);

    let reply = call_full(
        &app,
        "DELETE",
        &format!("/api/v1/me/sessions/{current_id}"),
        Some(&cookie_a),
        None,
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    let cleared = reply
        .headers
        .get("set-cookie")
        .and_then(|value| value.to_str().ok())
        .expect("cleared cookie");
    assert!(cleared.contains("koreograf_session=;"), "{cleared}");
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
    let (status, signed_out, _) =
        call(&app, "GET", "/api/v1/me", Some(&cookie_a), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{signed_out}");

    let (status, _, admin_cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(admin.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let admin_cookie = admin_cookie.expect("admin cookie");
    let (status, disabled, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/users/{other_user_id}"),
        Some(&admin_cookie),
        None,
        Some(json!({
            "display_name": "Other Session",
            "is_admin": false,
            "disabled": true,
            "password": "",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{disabled}");
    let (status, gone, _) = call(&app, "GET", "/api/v1/me", Some(&other_cookie), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{gone}");
}

#[tokio::test(flavor = "multi_thread")]
async fn browser_sessions_page_with_a_limit_and_keep_the_unpaged_list() {
    let harness = TestApp::boot("browser-session-pages", Options::default());
    let app = harness.app.clone();
    let admin = json!({"username": "admin", "password": "test-admin-pass"});
    let (status, me, cookie) = call(&app, "POST", "/api/v1/login", None, None, Some(admin)).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let cookie = cookie.expect("admin cookie");
    let admin_id = me["id"].as_str().expect("admin id");
    let values = (0..60)
        .map(|index| {
            format!(
                "('session-token-{index}', 'session-page-{index}', '{admin_id}', \
                 '2026-01-01T00:00:00Z', '2026-01-02T00:00:{index:02}Z', \
                 '2099-01-01T00:00:00Z')"
            )
        })
        .collect::<Vec<_>>();
    harness
        .execute_sql(&format!(
            "INSERT INTO sessions (token, id, user_id, created_at, last_seen_at, expires_at) \
             VALUES {}",
            values.join(", ")
        ))
        .await;

    let (status, first, _) = call(
        &app,
        "GET",
        "/api/v1/me/sessions?limit=10&offset=0",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["total"], 61, "{first}");
    let first = first["sessions"].as_array().expect("session page");
    assert_eq!(first.len(), 10, "{first:?}");

    let (status, second, _) = call(
        &app,
        "GET",
        "/api/v1/me/sessions?limit=10&offset=10",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    let second = second["sessions"].as_array().expect("session page");
    assert_eq!(second.len(), 10, "{second:?}");
    assert!(
        first
            .iter()
            .all(|one| second.iter().all(|two| one["id"] != two["id"])),
        "the pages overlap"
    );

    let (status, tail, _) = call(
        &app,
        "GET",
        "/api/v1/me/sessions?offset=59",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tail}");
    assert_eq!(tail["total"], 61, "{tail}");
    assert_eq!(
        tail["sessions"].as_array().expect("session page").len(),
        2,
        "{tail}"
    );

    let (status, unpaged, _) = call(
        &app,
        "GET",
        "/api/v1/me/sessions",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{unpaged}");
    assert_eq!(
        unpaged.as_array().expect("plain session array").len(),
        61,
        "{unpaged}"
    );

    let (status, invalid, _) = call(
        &app,
        "GET",
        "/api/v1/me/sessions?limit=nope",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
    assert_eq!(invalid["error"], "invalid_query_parameter");
}

#[tokio::test(flavor = "multi_thread")]
async fn account_responses_are_not_cached_and_ending_other_sessions_keeps_the_current_one() {
    let harness = TestApp::boot("bulk-session-revoke", Options::default());
    let app = harness.app.clone();
    let body = serde_json::to_vec(&json!({
        "username": "admin",
        "password": "test-admin-pass",
    }))
    .expect("login body");
    let first_agent = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";
    let second_agent = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                        (KHTML, like Gecko) Chrome/130.0 Safari/537.36";

    let (status, _, cookie_a) = call_raw_peer(
        &app,
        "POST",
        "/api/v1/login",
        loopback_peer(),
        None,
        &[
            ("content-type", "application/json"),
            ("user-agent", first_agent),
        ],
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie_a = cookie_a.expect("first cookie");

    let (status, _, cookie_b) = call_raw_peer(
        &app,
        "POST",
        "/api/v1/login",
        loopback_peer(),
        None,
        &[
            ("content-type", "application/json"),
            ("user-agent", second_agent),
        ],
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie_b = cookie_b.expect("second cookie");
    assert_ne!(cookie_a, cookie_b);

    let me = call_full(&app, "GET", "/api/v1/me", Some(&cookie_a), None, None).await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.body);
    let cache = me
        .headers
        .get("cache-control")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    assert!(cache.contains("no-store"), "{cache:?}");

    let sessions = call_full(
        &app,
        "GET",
        "/api/v1/me/sessions",
        Some(&cookie_a),
        None,
        None,
    )
    .await;
    assert_eq!(sessions.status, StatusCode::OK, "{}", sessions.body);
    let cache = sessions
        .headers
        .get("cache-control")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    assert!(cache.contains("no-store"), "{cache:?}");
    let listed = sessions.body.as_array().expect("session array");
    assert_eq!(listed.len(), 2, "{listed:?}");
    let current = listed
        .iter()
        .find(|session| session["current"] == true)
        .expect("current session");
    let current_id = current["id"].as_str().expect("current id").to_string();
    assert_eq!(current["user_agent"], first_agent);
    assert_eq!(current["source"], "127.0.0.1");
    let other = listed
        .iter()
        .find(|session| session["current"] == false)
        .expect("other session");
    assert_eq!(other["user_agent"], second_agent);
    assert_eq!(other["source"], "127.0.0.1");

    let reply = call_full(
        &app,
        "DELETE",
        "/api/v1/me/sessions?others=1",
        Some(&cookie_a),
        None,
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(
        reply.headers.get("set-cookie").is_none(),
        "the current session must stay signed in"
    );

    let (status, ended, _) = call(&app, "GET", "/api/v1/me", Some(&cookie_b), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{ended}");
    let (status, kept, _) = call(&app, "GET", "/api/v1/me", Some(&cookie_a), None, None).await;
    assert_eq!(status, StatusCode::OK, "{kept}");

    let (status, remaining, _) = call(
        &app,
        "GET",
        "/api/v1/me/sessions",
        Some(&cookie_a),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{remaining}");
    let remaining = remaining.as_array().expect("session array");
    assert_eq!(remaining.len(), 1, "{remaining:?}");
    assert_eq!(remaining[0]["id"], current_id.as_str());
    assert_eq!(remaining[0]["current"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_change_ends_the_other_sessions_but_keeps_the_current_one() {
    let harness = TestApp::boot("password-sessions", Options::default());
    let app = harness.app.clone();
    let (status, _, admin_cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let admin_cookie = admin_cookie.expect("admin cookie");

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/v1/users",
        Some(&admin_cookie),
        None,
        Some(json!({
            "username": "password-user",
            "display_name": "Password User",
            "password": "password-user-1",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let user_id = created["id"].as_str().expect("user id").to_string();

    let login = json!({"username": "password-user", "password": "password-user-1"});
    let (status, _, first_cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(login.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let first_cookie = first_cookie.expect("first cookie");
    let (status, _, second_cookie) =
        call(&app, "POST", "/api/v1/login", None, None, Some(login)).await;
    assert_eq!(status, StatusCode::OK);
    let second_cookie = second_cookie.expect("second cookie");
    assert_ne!(first_cookie, second_cookie);

    let (status, saved, _) = call(
        &app,
        "PUT",
        "/api/v1/me",
        Some(&first_cookie),
        None,
        Some(json!({
            "display_name": "Password User",
            "password": "password-user-2",
            "current_password": "password-user-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");

    let (status, ended, _) =
        call(&app, "GET", "/api/v1/me", Some(&second_cookie), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{ended}");
    let (status, kept, _) = call(&app, "GET", "/api/v1/me", Some(&first_cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    let (status, remaining, _) = call(
        &app,
        "GET",
        "/api/v1/me/sessions",
        Some(&first_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{remaining}");
    let remaining = remaining.as_array().expect("session array");
    assert_eq!(remaining.len(), 1, "{remaining:?}");
    assert_eq!(remaining[0]["current"], true);

    let (status, _, third_cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "password-user", "password": "password-user-2"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let third_cookie = third_cookie.expect("third cookie");
    let (status, _, fourth_cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "password-user", "password": "password-user-2"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let fourth_cookie = fourth_cookie.expect("fourth cookie");

    let (status, changed, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/users/{user_id}"),
        Some(&admin_cookie),
        None,
        Some(json!({
            "display_name": "Password User",
            "is_admin": false,
            "disabled": false,
            "password": "password-user-3"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    for cookie in [&third_cookie, &fourth_cookie, &first_cookie] {
        let (status, gone, _) = call(&app, "GET", "/api/v1/me", Some(cookie), None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{gone}");
    }
    let (status, admin_kept, _) =
        call(&app, "GET", "/api/v1/me", Some(&admin_cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{admin_kept}");
    let (status, old_body, _) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "password-user", "password": "password-user-2"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{old_body}");
    let (status, new_body, _) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "password-user", "password": "password-user-3"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{new_body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_password_change_requires_the_current_password() {
    let harness = TestApp::boot("password-confirm", Options::default());
    let app = harness.app.clone();
    let (status, _, admin_cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let admin_cookie = admin_cookie.expect("admin cookie");
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/v1/users",
        Some(&admin_cookie),
        None,
        Some(json!({
            "username": "current-password-user",
            "display_name": "Current Password User",
            "password": "current-pass-1",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let cookie = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "current-password-user", "password": "current-pass-1"})),
    )
    .await
    .2
    .expect("user cookie");

    let (status, missing, _) = call(
        &app,
        "PUT",
        "/api/v1/me",
        Some(&cookie),
        None,
        Some(json!({
            "display_name": "Current Password User",
            "password": "current-pass-2"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{missing}");
    assert_eq!(missing["error"], "current_password_is_wrong");

    let (status, wrong, _) = call(
        &app,
        "PUT",
        "/api/v1/me",
        Some(&cookie),
        None,
        Some(json!({
            "display_name": "Current Password User",
            "password": "current-pass-2",
            "current_password": "not-the-current-password"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
    assert_eq!(wrong["error"], "current_password_is_wrong");

    let (status, kept, _) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "current-password-user", "password": "current-pass-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{kept}");

    let (status, saved, _) = call(
        &app,
        "PUT",
        "/api/v1/me",
        Some(&cookie),
        None,
        Some(json!({
            "display_name": "Current Password User",
            "password": "current-pass-2",
            "current_password": "current-pass-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");

    let (status, old_password, _) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "current-password-user", "password": "current-pass-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{old_password}");
    let (status, new_password, _) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "current-password-user", "password": "current-pass-2"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{new_password}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ldap_profile_update_keeps_the_directory_password() {
    let harness = TestApp::boot("ldap-profile-password", Options::default());
    let app = harness.app.clone();
    harness
        .execute_sql(
            "INSERT INTO users (id, username, display_name, password_hash, auth_source, is_admin, created_at)
             VALUES ('ldap-profile-user', 'ldap-profile-user', 'LDAP User', NULL, 'ldap', 0, '2026-01-01T00:00:00Z')",
        )
        .await;
    harness
        .execute_sql(
            "INSERT INTO sessions (token, id, user_id, created_at, last_seen_at, expires_at)
             VALUES ('f4bc970c0f14dc50ad42b0b69f8f90de66e886f61855dac9dbc534a686202e66', 'ldap-profile-session', 'ldap-profile-user', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2099-01-01T00:00:00Z')",
        )
        .await;
    let cookie = "koreograf_session=ldap-profile-token";

    let (status, saved, _) = call(
        &app,
        "PUT",
        "/api/v1/me",
        Some(cookie),
        None,
        Some(json!({
            "display_name": "LDAP User Renamed",
            "email": null
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["display_name"], "LDAP User Renamed");

    let (status, directory, _) = call(
        &app,
        "PUT",
        "/api/v1/me",
        Some(cookie),
        None,
        Some(json!({
            "display_name": "LDAP User Renamed",
            "password": "ldap-pass-2",
            "current_password": "ldap-pass-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{directory}");
    assert_eq!(
        directory["error"],
        "the_password_comes_from_ldap_or_active_directory"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_display_name_stays_within_the_limit() {
    let harness = TestApp::boot("display-name-limit", Options::default());
    let app = harness.app.clone();
    let (status, _, cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("admin cookie");
    let long = "x".repeat(101);

    let (status, rejected, _) = call(
        &app,
        "POST",
        "/api/v1/users",
        Some(&cookie),
        None,
        Some(json!({
            "username": "long-display-name",
            "display_name": long,
            "password": "long-display-name-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(
        rejected["error"],
        "display_name_needs_at_most_100_characters"
    );

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/v1/users",
        Some(&cookie),
        None,
        Some(json!({
            "username": "display-name-user",
            "display_name": "Display Name User",
            "password": "display-name-user-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().expect("user id").to_string();

    let (status, rejected, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/users/{id}"),
        Some(&cookie),
        None,
        Some(json!({
            "display_name": "x".repeat(101),
            "is_admin": false,
            "disabled": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(
        rejected["error"],
        "display_name_needs_at_most_100_characters"
    );

    let (status, saved, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/users/{id}"),
        Some(&cookie),
        None,
        Some(json!({
            "display_name": "y".repeat(100),
            "is_admin": false,
            "disabled": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["display_name"], "y".repeat(100));

    let (status, rejected, _) = call(
        &app,
        "PUT",
        "/api/v1/me",
        Some(&cookie),
        None,
        Some(json!({"display_name": long, "email": null})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(
        rejected["error"],
        "display_name_needs_at_most_100_characters"
    );
}

fn generated_admin_setup(label: &str) -> (std::path::PathBuf, axum::Router) {
    let dir = temp_dir(label);
    let mut cfg = config(&dir, &Options::default());
    cfg.admin_password = None;
    let state = koreograf::boot(cfg).expect("boot");
    (dir, koreograf::router(state))
}

fn setup_password(path: &std::path::Path) -> String {
    std::fs::read_to_string(path)
        .expect("setup file")
        .trim()
        .to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_admin_sign_in_removes_the_setup_password_file() {
    let (dir, app) = generated_admin_setup("setup-first-signin");
    let path = dir.join("initial-admin-password");
    assert!(path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let password = setup_password(&path);
    let (status, body, _) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "admin", "password": password})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!path.exists());
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_the_admin_password_removes_the_setup_password_file() {
    let (dir, app) = generated_admin_setup("setup-password-change");
    let path = dir.join("initial-admin-password");
    let initial = setup_password(&path);
    let cookie = login(&app, "admin", &initial).await;
    assert!(!path.exists());
    std::fs::write(&path, "stale\n").expect("setup file");

    let (status, body, _) = call(
        &app,
        "PUT",
        "/api/me",
        Some(&cookie),
        None,
        Some(json!({
            "display_name": "Administrator",
            "current_password": initial,
            "password": "new-admin-pass"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!path.exists());
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admin_password_reset_removes_the_setup_password_file() {
    let (dir, app) = generated_admin_setup("setup-admin-reset");
    let path = dir.join("initial-admin-password");
    let initial = setup_password(&path);
    let cookie = login(&app, "admin", &initial).await;
    std::fs::write(&path, "stale\n").expect("setup file");

    let (status, me, _) = call(&app, "GET", "/api/me", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let id = me["id"].as_str().expect("admin id");
    let (status, body, _) = call(
        &app,
        "PUT",
        &format!("/api/users/{id}"),
        Some(&cookie),
        None,
        Some(json!({
            "display_name": "Administrator",
            "is_admin": true,
            "disabled": false,
            "password": "new-admin-pass"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!path.exists());
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_setup_password_file_does_not_break_boot() {
    let (dir, app) = generated_admin_setup("setup-missing");
    let path = dir.join("initial-admin-password");
    let initial = setup_password(&path);
    drop(app);
    std::fs::remove_file(&path).expect("remove setup file");

    let mut cfg = config(&dir, &Options::default());
    cfg.admin_password = None;
    let state = koreograf::boot(cfg).expect("boot without the setup file");
    let app = koreograf::router(state);
    assert!(!path.exists());
    let (status, body, _) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "admin", "password": initial})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}
