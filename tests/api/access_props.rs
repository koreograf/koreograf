#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::http::StatusCode;
use proptest::prelude::*;
use proptest::test_runner::{Config as ProptestConfig, TestRunner};
use serde_json::{json, Value};
use tokio::runtime::Runtime;

use crate::common::{call_bearer_team, call_raw_headers, Options, TestApp};
use crate::route_table::{protected_read_paths, Route, ROUTES};

const HOST: &str = "example.test";
const PUBLIC_HOOK_ROUTE: &str = "/hooks/{id}/{token}";

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
}

fn boot(rt: &Runtime, label: &str) -> TestApp {
    rt.block_on(async {
        TestApp::boot(
            label,
            Options {
                mcp: false,
                ..Options::default()
            },
        )
    })
}

fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        max_shrink_iters: 64,
        ..ProptestConfig::default()
    }
}

fn scheme() -> impl Strategy<Value = (&'static str, bool)> {
    prop_oneof![
        Just(("http", true)),
        Just(("HTTP", true)),
        Just(("https", false)),
        Just(("Https", false)),
    ]
}

fn userinfo() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        4 => Just(""),
        1 => Just("user@"),
        1 => Just("user:secret@"),
    ]
}

fn host() -> impl Strategy<Value = (&'static str, bool)> {
    prop_oneof![
        4 => Just(("example.test", true)),
        2 => Just(("EXAMPLE.TEST", true)),
        1 => Just(("example.test.", false)),
        1 => Just(("evil.test", false)),
        1 => Just(("127.0.0.1", false)),
        1 => Just(("localhost", false)),
    ]
}

fn port() -> impl Strategy<Value = Option<u16>> {
    prop_oneof![
        3 => Just(None),
        3 => Just(Some(80)),
        1 => Just(Some(443)),
        1 => Just(Some(8080)),
        2 => (1u16..=65535).prop_map(Some),
    ]
}

fn suffix() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        4 => Just(""),
        1 => Just("/"),
        1 => Just("/path"),
        1 => Just("?query=1"),
        1 => Just("/path#fragment"),
    ]
}

fn origin_value() -> impl Strategy<Value = (String, bool)> {
    (scheme(), userinfo(), host(), port(), suffix()).prop_map(
        |((scheme, scheme_ok), userinfo, (host, host_ok), port, suffix)| {
            let port_text = port.map(|value| format!(":{value}")).unwrap_or_default();
            let value = format!("{scheme}://{userinfo}{host}{port_text}{suffix}");
            let effective = port.unwrap_or(80);
            (value, scheme_ok && host_ok && effective == 80)
        },
    )
}

fn error_key(body: &Value) -> String {
    body["error"].as_str().unwrap_or_default().to_string()
}

#[test]
fn a_state_changing_request_origin_must_equal_the_request_host() {
    let rt = runtime();
    let app = boot(&rt, "prop-origin");
    let (cookie, _) = rt.block_on(app.sign_in());
    let mut runner = TestRunner::new(config(64));
    let app_ref = &app;
    let cookie_ref = &cookie;
    runner
        .run(
            &(origin_value(), any::<bool>()),
            |((origin, allowed), referer)| {
                let header = if referer { "referer" } else { "origin" };
                for use_cookie in [false, true] {
                    let (path, body, session) = if use_cookie {
                        (
                            "/api/login",
                            Some(br#"{"username":""}"#.to_vec()),
                            Some(cookie_ref.as_str()),
                        )
                    } else {
                        ("/api/logout", None, None)
                    };
                    let (status, bytes, _) = rt.block_on(call_raw_headers(
                        &app_ref.app,
                        "POST",
                        path,
                        session,
                        &[
                            ("host", HOST),
                            (header, origin.as_str()),
                            ("content-type", "application/json"),
                        ],
                        body,
                    ));
                    let reply: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                    if allowed {
                        prop_assert_ne!(
                            status,
                            StatusCode::FORBIDDEN,
                            "{}: {} from {} must pass",
                            header,
                            origin,
                            HOST
                        );
                    } else {
                        prop_assert_eq!(
                            status,
                            StatusCode::FORBIDDEN,
                            "{}: {} from {} must be refused",
                            header,
                            origin,
                            HOST
                        );
                        prop_assert_eq!(
                            error_key(&reply),
                            "cross_origin_request_is_not_allowed",
                            "{}: {}",
                            header,
                            origin
                        );
                    }
                }
                Ok(())
            },
        )
        .expect("only the request host origin passes");
}

fn scalar() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|number| json!(number)),
        proptest::string::string_regex("[ -~]{0,24}")
            .expect("string regex")
            .prop_map(Value::String),
    ]
}

fn json_value() -> impl Strategy<Value = Value> {
    prop_oneof![
        scalar(),
        proptest::collection::vec(scalar(), 0..4).prop_map(Value::Array),
        proptest::collection::btree_map(
            proptest::string::string_regex("[a-z_]{1,8}").expect("key regex"),
            any::<i64>(),
            0..4,
        )
        .prop_map(|map| Value::Object(map.into_iter().map(|(k, v)| (k, json!(v))).collect())),
    ]
}

fn uri(route: &Route) -> String {
    format!("/api{}", route.path)
}

fn write_method(method: &str) -> bool {
    matches!(method, "POST" | "PUT" | "PATCH" | "DELETE")
}

#[test]
fn a_read_token_changes_no_state_on_any_route_or_method() {
    let rt = runtime();
    let app = boot(&rt, "prop-read-token");
    let (cookie, team) = rt.block_on(app.sign_in());
    let (status, token) = rt.block_on(app.call(
        "POST",
        "/api/me/tokens",
        Some(&cookie),
        None,
        Some(json!({"name": "prop-read", "scope": "read"})),
    ));
    assert_eq!(status, StatusCode::CREATED, "{token}");
    let secret = token["secret"].as_str().expect("token secret").to_string();

    for suffix in protected_read_paths() {
        assert!(
            ROUTES
                .iter()
                .any(|route| route.path.ends_with(suffix.as_str())),
            "protected read {suffix} is missing from ROUTES"
        );
        let (status, reply) = rt.block_on(call_bearer_team(
            &app.app,
            "GET",
            &format!("/api{suffix}"),
            &secret,
            None,
            None,
        ));
        assert_eq!(status, StatusCode::FORBIDDEN, "{suffix}: {reply}");
        assert_eq!(error_key(&reply), "token_is_read_only", "{suffix}");
    }

    let mut runner = TestRunner::new(config(3));
    let app_ref = &app;
    let team_ref = &team;
    let secret_ref = &secret;
    runner
        .run(&json_value(), |body| {
            for route in ROUTES {
                if route.path == PUBLIC_HOOK_ROUTE {
                    continue;
                }
                let target = uri(route);
                prop_assert!(
                    !route.path.contains(' '),
                    "route table path has whitespace: {}",
                    route.path
                );
                if write_method(route.method) {
                    let (status, reply) = rt.block_on(call_bearer_team(
                        &app_ref.app,
                        route.method,
                        &target,
                        secret_ref,
                        Some(team_ref),
                        Some(body.clone()),
                    ));
                    prop_assert_eq!(
                        status,
                        StatusCode::FORBIDDEN,
                        "{} {} accepted a read token with {:?}: {}",
                        route.method,
                        route.path,
                        body,
                        reply
                    );
                    prop_assert_eq!(
                        error_key(&reply),
                        "token_is_read_only",
                        "{} {}",
                        route.method,
                        route.path
                    );
                }
                for method in ["POST", "PUT", "PATCH", "DELETE"] {
                    let (status, reply) = rt.block_on(call_bearer_team(
                        &app_ref.app,
                        method,
                        &target,
                        secret_ref,
                        Some(team_ref),
                        Some(body.clone()),
                    ));
                    prop_assert_eq!(
                        status,
                        StatusCode::FORBIDDEN,
                        "{} {} accepted a read token with {:?}: {}",
                        method,
                        route.path,
                        body,
                        reply
                    );
                    prop_assert_eq!(
                        error_key(&reply),
                        "token_is_read_only",
                        "{} {}",
                        method,
                        route.path
                    );
                }
            }
            Ok(())
        })
        .expect("a read token never writes");
}

fn public_route(path: &str) -> bool {
    matches!(
        path,
        "/login" | "/logout" | "/version" | "/maintenance" | PUBLIC_HOOK_ROUTE
    )
}

#[test]
fn a_disabled_account_is_refused_on_every_route() {
    let rt = runtime();
    let app = boot(&rt, "prop-disabled");
    let (admin, team) = rt.block_on(app.sign_in());
    let (status, created) = rt.block_on(app.call(
        "POST",
        "/api/users",
        Some(&admin),
        None,
        Some(json!({
            "username": "prop-disabled",
            "password": "prop-disabled-pass",
            "display_name": "Prop disabled"
        })),
    ));
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let user_id = created["id"].as_str().expect("user id").to_string();
    let (status, added) = rt.block_on(app.call(
        "POST",
        &format!("/api/teams/{team}/members"),
        Some(&admin),
        Some(&team),
        Some(json!({"username": "prop-disabled", "role": "owner"})),
    ));
    assert_eq!(status, StatusCode::CREATED, "{added}");
    let session = rt.block_on(app.login("prop-disabled", "prop-disabled-pass"));
    let (status, token) = rt.block_on(app.call(
        "POST",
        "/api/me/tokens",
        Some(&session),
        None,
        Some(json!({"name": "prop-disabled", "scope": "read"})),
    ));
    assert_eq!(status, StatusCode::CREATED, "{token}");
    let secret = token["secret"].as_str().expect("token secret").to_string();
    let (status, disabled) = rt.block_on(app.call(
        "PUT",
        &format!("/api/users/{user_id}"),
        Some(&admin),
        None,
        Some(json!({
            "display_name": "Prop disabled",
            "is_admin": false,
            "disabled": true
        })),
    ));
    assert_eq!(status, StatusCode::OK, "{disabled}");

    let (status, service) = rt.block_on(app.call(
        "POST",
        "/api/service-accounts",
        Some(&admin),
        None,
        Some(json!({
            "username": "prop-disabled-service",
            "display_name": "Prop disabled service",
            "teams": [{"team_id": team, "role": "owner"}]
        })),
    ));
    assert_eq!(status, StatusCode::CREATED, "{service}");
    let service_id = service["id"].as_str().expect("service id").to_string();
    let (status, service_token) = rt.block_on(app.call(
        "POST",
        &format!("/api/service-accounts/{service_id}/tokens"),
        Some(&admin),
        None,
        Some(json!({"name": "prop-disabled-service", "scope": "read"})),
    ));
    assert_eq!(status, StatusCode::CREATED, "{service_token}");
    let service_secret = service_token["secret"]
        .as_str()
        .expect("service token secret")
        .to_string();
    let (status, service_disabled) = rt.block_on(app.call(
        "PUT",
        &format!("/api/users/{service_id}"),
        Some(&admin),
        None,
        Some(json!({
            "display_name": "Prop disabled service",
            "is_admin": false,
            "disabled": true
        })),
    ));
    assert_eq!(status, StatusCode::OK, "{service_disabled}");

    let mut runner = TestRunner::new(config(2));
    let app_ref = &app;
    let team_ref = &team;
    let session_ref = &session;
    let secret_ref = &secret;
    let service_secret_ref = &service_secret;
    runner
        .run(&json_value(), |body| {
            for route in ROUTES {
                if public_route(route.path) {
                    continue;
                }
                let target = uri(route);
                let payload = write_method(route.method).then(|| body.clone());
                let (status, reply) = rt.block_on(app_ref.call(
                    route.method,
                    &target,
                    Some(session_ref),
                    Some(team_ref),
                    payload,
                ));
                prop_assert_eq!(
                    status,
                    StatusCode::UNAUTHORIZED,
                    "{} {} accepted a disabled session: {}",
                    route.method,
                    route.path,
                    reply
                );
                prop_assert_eq!(
                    error_key(&reply),
                    "sign_in_is_required",
                    "{} {}",
                    route.method,
                    route.path
                );
                let (status, reply) = rt.block_on(call_bearer_team(
                    &app_ref.app,
                    route.method,
                    &target,
                    secret_ref,
                    Some(team_ref),
                    write_method(route.method).then(|| body.clone()),
                ));
                prop_assert_eq!(
                    status,
                    StatusCode::UNAUTHORIZED,
                    "{} {} accepted a disabled token: {}",
                    route.method,
                    route.path,
                    reply
                );
                prop_assert_eq!(
                    error_key(&reply),
                    "sign_in_is_required",
                    "{} {}",
                    route.method,
                    route.path
                );
                let (status, reply) = rt.block_on(call_bearer_team(
                    &app_ref.app,
                    route.method,
                    &target,
                    service_secret_ref,
                    Some(team_ref),
                    write_method(route.method).then(|| body.clone()),
                ));
                prop_assert_eq!(
                    status,
                    StatusCode::UNAUTHORIZED,
                    "{} {} accepted a disabled service account token: {}",
                    route.method,
                    route.path,
                    reply
                );
                prop_assert_eq!(
                    error_key(&reply),
                    "sign_in_is_required",
                    "{} {}",
                    route.method,
                    route.path
                );
            }
            Ok(())
        })
        .expect("a disabled account never authenticates");
}

struct ForeignIds {
    credential: String,
    environment: String,
    hook: String,
    inventory: String,
    project: String,
    schedule: String,
    service_account: String,
    template: String,
    template_group: String,
    workflow: String,
}

fn foreign_id<'a>(path: &str, ids: &'a ForeignIds) -> Option<&'a str> {
    let id = if path.starts_with("/credentials/") {
        &ids.credential
    } else if path.starts_with("/environments/") {
        &ids.environment
    } else if path.starts_with("/hooks/") {
        &ids.hook
    } else if path.starts_with("/inventories/") {
        &ids.inventory
    } else if path.starts_with("/projects/") {
        &ids.project
    } else if path.starts_with("/schedules/") {
        &ids.schedule
    } else if path.starts_with("/service-accounts/") {
        &ids.service_account
    } else if path.starts_with("/template-groups/") {
        &ids.template_group
    } else if path.starts_with("/templates/") {
        &ids.template
    } else if path.starts_with("/workflows/") {
        &ids.workflow
    } else {
        return None;
    };
    Some(id.as_str())
}

fn filled(path: &str, id: &str) -> String {
    path.replace("{id}", id)
        .replace("{source_id}", &uuid::Uuid::new_v4().to_string())
        .replace("{token_id}", &uuid::Uuid::new_v4().to_string())
        .replace("{user_id}", &uuid::Uuid::new_v4().to_string())
        .replace("{name}", "proptest")
}

#[test]
fn foreign_and_missing_team_ids_answer_the_same_way() {
    let rt = runtime();
    let app = boot(&rt, "prop-foreign");
    let (admin, team) = rt.block_on(app.sign_in());
    let create = |method: &str, path: String, cookie: &str, team: Option<&str>, body: Value| {
        rt.block_on(app.call(method, &path, Some(cookie), team, Some(body)))
    };
    let created = |method: &str, path: String, cookie: &str, team: Option<&str>, body: Value| {
        let (status, reply) = create(method, path, cookie, team, body);
        assert_eq!(status, StatusCode::CREATED, "{reply}");
        reply
    };

    let user = created(
        "POST",
        "/api/users".into(),
        &admin,
        None,
        json!({
            "username": "prop-foreign-owner",
            "password": "prop-foreign-pass",
            "display_name": "Prop foreign"
        }),
    );
    let user_id = user["id"].as_str().expect("user id").to_string();
    let (status, added) = rt.block_on(app.call(
        "POST",
        &format!("/api/teams/{team}/members"),
        Some(&admin),
        Some(&team),
        Some(json!({"username": "prop-foreign-owner", "role": "owner"})),
    ));
    assert_eq!(status, StatusCode::CREATED, "{added}");
    let owner = rt.block_on(app.login("prop-foreign-owner", "prop-foreign-pass"));
    let other = created(
        "POST",
        "/api/teams".into(),
        &admin,
        Some(&team),
        json!({"name": "Prop foreign team"}),
    );
    let other_team = other["id"].as_str().expect("other team").to_string();
    let other_team = other_team.as_str();

    let credential = created(
        "POST",
        "/api/credentials".into(),
        &admin,
        Some(other_team),
        json!({"name": "Prop foreign", "kind": "scm", "secret": {"password": "x"}}),
    );
    let inventory = created(
        "POST",
        "/api/inventories".into(),
        &admin,
        Some(other_team),
        json!({"name": "Prop foreign", "body": "[web]\nweb-1\n"}),
    );
    let demo = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples/demo")
        .display()
        .to_string();
    let project = created(
        "POST",
        "/api/projects".into(),
        &admin,
        Some(other_team),
        json!({"name": "Prop foreign", "source_type": "path", "source": demo}),
    );
    let environment = created(
        "POST",
        "/api/environments".into(),
        &admin,
        Some(other_team),
        json!({"name": "Prop foreign", "image": "alpine", "tool": "shell"}),
    );
    let template = created(
        "POST",
        "/api/templates".into(),
        &admin,
        Some(other_team),
        json!({
            "name": "Prop foreign",
            "tool": "shell",
            "spec": {"script": "true"}
        }),
    );
    let template_id = template["id"].as_str().expect("template id").to_string();
    let workflow = created(
        "POST",
        "/api/workflows".into(),
        &admin,
        Some(other_team),
        json!({"name": "Prop foreign"}),
    );
    let hook = created(
        "POST",
        "/api/hooks".into(),
        &admin,
        Some(other_team),
        json!({
            "name": "Prop foreign",
            "match_alertname": "DiskSpaceLow",
            "template_id": template_id
        }),
    );
    let group = created(
        "POST",
        "/api/template-groups".into(),
        &admin,
        Some(other_team),
        json!({"name": "Prop foreign"}),
    );
    let service_account = created(
        "POST",
        "/api/service-accounts".into(),
        &admin,
        None,
        json!({
            "username": "prop-foreign-service",
            "display_name": "Prop foreign",
            "teams": [{"team_id": other_team, "role": "viewer"}]
        }),
    );
    let schedule = created(
        "POST",
        format!("/api/templates/{template_id}/schedules"),
        &admin,
        Some(other_team),
        json!({
            "name": "Prop foreign",
            "timezone": "Europe/Berlin",
            "start_date": "2026-01-05",
            "start_time": "10:00",
            "frequency": "daily"
        }),
    );
    let _ = user_id;
    let ids = ForeignIds {
        credential: credential["id"].as_str().expect("credential").to_string(),
        environment: environment["id"].as_str().expect("environment").to_string(),
        hook: hook["id"].as_str().expect("hook").to_string(),
        inventory: inventory["id"].as_str().expect("inventory").to_string(),
        project: project["id"].as_str().expect("project").to_string(),
        schedule: schedule["id"].as_str().expect("schedule").to_string(),
        service_account: service_account["id"]
            .as_str()
            .expect("service account")
            .to_string(),
        template: template_id,
        template_group: group["id"].as_str().expect("group").to_string(),
        workflow: workflow["id"].as_str().expect("workflow").to_string(),
    };

    for route in ROUTES {
        let Some(id) = foreign_id(route.path, &ids) else {
            continue;
        };
        let body = match route.shape {
            crate::route_table::Shape::Strict(_) => Some(crate::route_table::strict_body(route)),
            _ => None,
        };
        let foreign = filled(route.path, id);
        let missing = filled(route.path, &uuid::Uuid::new_v4().to_string());
        let (foreign_status, foreign_reply) = rt.block_on(app.call(
            route.method,
            &format!("/api{foreign}"),
            Some(&owner),
            Some(&team),
            body.clone(),
        ));
        let (missing_status, missing_reply) = rt.block_on(app.call(
            route.method,
            &format!("/api{missing}"),
            Some(&owner),
            Some(&team),
            body,
        ));
        assert_eq!(
            foreign_status, missing_status,
            "{} {}: foreign {foreign} and missing {missing} differ: {foreign_reply} / {missing_reply}",
            route.method, route.path
        );
        assert_eq!(
            foreign_reply, missing_reply,
            "{} {}: foreign {foreign} and missing {missing} differ",
            route.method, route.path
        );
    }
}

#[test]
fn only_the_session_that_changes_the_password_survives() {
    let rt = runtime();
    let app = boot(&rt, "prop-password-sessions");
    let (admin, team) = rt.block_on(app.sign_in());
    for earlier in 0..=5usize {
        let username = format!("prop-session-{earlier}");
        let (status, user) = rt.block_on(app.call(
            "POST",
            "/api/users",
            Some(&admin),
            None,
            Some(json!({
                "username": username,
                "password": "prop-session-pass",
                "display_name": "Prop session"
            })),
        ));
        assert_eq!(status, StatusCode::CREATED, "{user}");
        let (status, added) = rt.block_on(app.call(
            "POST",
            &format!("/api/teams/{team}/members"),
            Some(&admin),
            Some(&team),
            Some(json!({"username": username, "role": "viewer"})),
        ));
        assert_eq!(status, StatusCode::CREATED, "{added}");
        let mut sessions = Vec::new();
        for _ in 0..=earlier {
            sessions.push(rt.block_on(app.login(&username, "prop-session-pass")));
        }
        let current = sessions.last().expect("current session").clone();
        let (status, token) = rt.block_on(app.call(
            "POST",
            "/api/me/tokens",
            Some(&current),
            None,
            Some(json!({"name": "prop-session", "scope": "read"})),
        ));
        assert_eq!(status, StatusCode::CREATED, "{token}");
        let secret = token["secret"].as_str().expect("token secret").to_string();
        let (status, changed) = rt.block_on(app.call(
            "PUT",
            "/api/me",
            Some(&current),
            None,
            Some(json!({
                "display_name": "Prop session",
                "password": "prop-session-new-pass",
                "current_password": "prop-session-pass"
            })),
        ));
        assert_eq!(status, StatusCode::OK, "{changed}");
        for old in &sessions[..sessions.len() - 1] {
            let (status, reply) = rt.block_on(app.call("GET", "/api/me", Some(old), None, None));
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{earlier}: {reply}");
        }
        let (status, reply) = rt.block_on(app.call("GET", "/api/me", Some(&current), None, None));
        assert_eq!(status, StatusCode::OK, "{earlier}: {reply}");
        let (status, reply) = rt.block_on(call_bearer_team(
            &app.app, "GET", "/api/me", &secret, None, None,
        ));
        assert_eq!(status, StatusCode::OK, "{earlier}: {reply}");
    }
}

#[test]
fn an_admin_never_removes_their_own_team_membership() {
    let rt = runtime();
    let app = boot(&rt, "prop-self-removal");
    let (admin, team) = rt.block_on(app.sign_in());
    let (status, me) = rt.block_on(app.call("GET", "/api/me", Some(&admin), None, None));
    assert_eq!(status, StatusCode::OK, "{me}");
    let admin_id = me["id"].as_str().expect("admin id").to_string();
    for index in 0..3 {
        let username = format!("prop-edit-{index}");
        let (status, user) = rt.block_on(app.call(
            "POST",
            "/api/users",
            Some(&admin),
            None,
            Some(json!({
                "username": username,
                "password": "prop-edit-pass",
                "display_name": "Prop edit"
            })),
        ));
        assert_eq!(status, StatusCode::CREATED, "{user}");
        let (status, added) = rt.block_on(app.call(
            "POST",
            &format!("/api/teams/{team}/members"),
            Some(&admin),
            Some(&team),
            Some(json!({"username": username, "role": "viewer"})),
        ));
        assert_eq!(status, StatusCode::CREATED, "{added}");
    }
    let mut runner = TestRunner::new(config(8));
    let app_ref = &app;
    let admin_ref = &admin;
    let team_ref = &team;
    let admin_id_ref = &admin_id;
    runner
        .run(
            &proptest::collection::vec((0usize..4, any::<bool>()), 0..8),
            |ops| {
                for (target, add) in ops.iter().copied() {
                    let member = if target == 0 {
                        admin_id_ref.as_str()
                    } else {
                        match target {
                            1 => "prop-edit-0",
                            2 => "prop-edit-1",
                            _ => "prop-edit-2",
                        }
                    };
                    let target_uri = format!("/api/teams/{team_ref}/members/{member}");
                    let (status, reply) = if target == 0 {
                        rt.block_on(app_ref.call(
                            "DELETE",
                            &target_uri,
                            Some(admin_ref),
                            Some(team_ref),
                            None,
                        ))
                    } else if add {
                        rt.block_on(app_ref.call(
                            "POST",
                            &format!("/api/teams/{team_ref}/members"),
                            Some(admin_ref),
                            Some(team_ref),
                            Some(json!({"username": member, "role": "viewer"})),
                        ))
                    } else {
                        rt.block_on(app_ref.call(
                            "DELETE",
                            &target_uri,
                            Some(admin_ref),
                            Some(team_ref),
                            None,
                        ))
                    };
                    if target == 0 {
                        prop_assert_eq!(status, StatusCode::BAD_REQUEST, "{}", reply);
                        prop_assert_eq!(
                            error_key(&reply),
                            "you_cannot_remove_yourself_from_the_team"
                        );
                    }
                    let (status, me) =
                        rt.block_on(app_ref.call("GET", "/api/me", Some(admin_ref), None, None));
                    prop_assert_eq!(status, StatusCode::OK, "{}", me);
                    prop_assert!(
                        me["teams"].as_array().is_some_and(|teams| teams
                            .iter()
                            .any(|item| item["id"] == team_ref.as_str())),
                        "the admin lost the team after {:?}: {}",
                        ops,
                        me
                    );
                }
                Ok(())
            },
        )
        .expect("an admin keeps their own membership");
}
