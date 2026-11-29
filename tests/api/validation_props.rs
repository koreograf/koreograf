#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use proptest::prelude::*;
use proptest::string::string_regex;
use proptest::test_runner::{Config as ProptestConfig, TestRunner};
use serde_json::{json, Map, Value};
use tokio::runtime::Runtime;

use crate::common::{call_raw_headers, job_count, wait_for_job, Options, TestApp};

const ROUTE_PREFIX: &str = "/api";

#[derive(Clone, Copy)]
enum Shape {
    Strict(fn() -> Value),
    AnyJson,
    Raw,
    None,
}

struct Route {
    method: &'static str,
    path: &'static str,
    shape: Shape,
}

fn empty() -> Value {
    json!({})
}

fn login_body() -> Value {
    json!({"username": "admin", "password": "test-admin-pass"})
}

fn me_body() -> Value {
    json!({"display_name": "Admin"})
}

fn token_body() -> Value {
    json!({"name": "proptest"})
}

fn user_body() -> Value {
    json!({"username": "prop-user", "password": "prop-user-pass", "display_name": "Prop"})
}

fn user_update_body() -> Value {
    json!({"display_name": "Prop", "is_admin": false, "disabled": false})
}

fn team_body() -> Value {
    json!({"name": "Prop team"})
}

fn member_body() -> Value {
    json!({"username": "prop-user", "role": "viewer"})
}

fn organization_body() -> Value {
    json!({"name": "Prop org"})
}

fn chat_body() -> Value {
    json!({"message": "hello"})
}

fn action_body() -> Value {
    json!({"id": "proptest"})
}

fn credential_body() -> Value {
    json!({"name": "prop-cred", "kind": "ssh", "secret": {}})
}

fn credential_update_body() -> Value {
    json!({"name": "prop-cred"})
}

fn import_body() -> Value {
    json!({"project_id": "proptest", "path": "hosts.ini"})
}

fn netbox_body() -> Value {
    json!({"name": "prop-netbox"})
}

fn source_body() -> Value {
    json!({"kind": "static"})
}

fn inventory_body() -> Value {
    json!({"name": "prop-inventory"})
}

fn inventory_update_body() -> Value {
    json!({"name": "prop-inventory"})
}

fn environment_body() -> Value {
    json!({"name": "prop-environment", "image": "alpine", "tool": "shell"})
}

fn settings_body() -> Value {
    json!({"ldap": {}, "proxy": {}, "runner": "local", "job_timeout_secs": 60})
}

fn database_target_body() -> Value {
    json!({"host": "db.test", "database": "koreograf", "user": "koreograf"})
}

fn database_start_body() -> Value {
    json!({"id": "proptest"})
}

fn project_body() -> Value {
    json!({"name": "prop-project", "source_type": "local", "source": "."})
}

fn project_update_body() -> Value {
    json!({"name": "prop-project"})
}

fn template_body() -> Value {
    json!({"name": "prop-template", "tool": "shell", "spec": {"script": "echo ok"}})
}

fn template_group_body() -> Value {
    json!({"name": "prop-group"})
}

fn template_group_save_body() -> Value {
    json!({"groups": []})
}

fn schedule_body() -> Value {
    json!({
        "name": "prop-schedule",
        "timezone": "Europe/Berlin",
        "start_date": "2026-01-05",
        "start_time": "10:00",
        "frequency": "daily"
    })
}

fn schedule_preview_body() -> Value {
    json!({
        "timezone": "Europe/Berlin",
        "start_date": "2026-01-05",
        "start_time": "10:00",
        "frequency": "daily"
    })
}

fn enabled_body() -> Value {
    json!({"enabled": true})
}

fn missed_body() -> Value {
    json!({"accept": true})
}

fn service_account_body() -> Value {
    json!({"username": "prop-service", "display_name": "Prop service"})
}

fn workflow_body() -> Value {
    json!({"name": "prop-workflow"})
}

fn hook_body() -> Value {
    json!({"name": "prop-hook", "match_alertname": "DiskSpaceLow"})
}

const ROUTES: &[Route] = &[
    Route {
        method: "POST",
        path: "/login",
        shape: Shape::Strict(login_body),
    },
    Route {
        method: "POST",
        path: "/logout",
        shape: Shape::None,
    },
    Route {
        method: "PUT",
        path: "/me",
        shape: Shape::Strict(me_body),
    },
    Route {
        method: "POST",
        path: "/me/tokens",
        shape: Shape::Strict(token_body),
    },
    Route {
        method: "POST",
        path: "/users",
        shape: Shape::Strict(user_body),
    },
    Route {
        method: "PUT",
        path: "/users/{id}",
        shape: Shape::Strict(user_update_body),
    },
    Route {
        method: "POST",
        path: "/teams",
        shape: Shape::Strict(team_body),
    },
    Route {
        method: "PUT",
        path: "/teams/{id}",
        shape: Shape::Strict(team_body),
    },
    Route {
        method: "POST",
        path: "/teams/{id}/members",
        shape: Shape::Strict(member_body),
    },
    Route {
        method: "POST",
        path: "/organizations",
        shape: Shape::Strict(organization_body),
    },
    Route {
        method: "PUT",
        path: "/organizations/{id}",
        shape: Shape::Strict(organization_body),
    },
    Route {
        method: "POST",
        path: "/assistant/chat",
        shape: Shape::Strict(chat_body),
    },
    Route {
        method: "POST",
        path: "/assistant/confirm",
        shape: Shape::Strict(action_body),
    },
    Route {
        method: "POST",
        path: "/assistant/cancel",
        shape: Shape::Strict(action_body),
    },
    Route {
        method: "POST",
        path: "/credentials",
        shape: Shape::Strict(credential_body),
    },
    Route {
        method: "PUT",
        path: "/credentials/{id}",
        shape: Shape::Strict(credential_update_body),
    },
    Route {
        method: "POST",
        path: "/inventories/import",
        shape: Shape::Strict(import_body),
    },
    Route {
        method: "POST",
        path: "/inventories/netbox",
        shape: Shape::Strict(netbox_body),
    },
    Route {
        method: "POST",
        path: "/inventories/netbox/test",
        shape: Shape::Strict(empty),
    },
    Route {
        method: "POST",
        path: "/inventories/netbox/preview",
        shape: Shape::Strict(empty),
    },
    Route {
        method: "POST",
        path: "/inventories/{id}/sync",
        shape: Shape::None,
    },
    Route {
        method: "POST",
        path: "/inventories/{id}/sources",
        shape: Shape::Strict(source_body),
    },
    Route {
        method: "PUT",
        path: "/inventories/{id}/sources/{source_id}",
        shape: Shape::Strict(empty),
    },
    Route {
        method: "POST",
        path: "/inventories/{id}/sources/{source_id}/sync",
        shape: Shape::None,
    },
    Route {
        method: "POST",
        path: "/inventories",
        shape: Shape::Strict(inventory_body),
    },
    Route {
        method: "PUT",
        path: "/inventories/{id}",
        shape: Shape::Strict(inventory_update_body),
    },
    Route {
        method: "POST",
        path: "/environments",
        shape: Shape::Strict(environment_body),
    },
    Route {
        method: "PUT",
        path: "/environments/{id}",
        shape: Shape::Strict(environment_body),
    },
    Route {
        method: "POST",
        path: "/jobs/{id}/cancel",
        shape: Shape::None,
    },
    Route {
        method: "POST",
        path: "/jobs/{id}/relaunch",
        shape: Shape::Strict(empty),
    },
    Route {
        method: "PUT",
        path: "/settings",
        shape: Shape::Strict(settings_body),
    },
    Route {
        method: "POST",
        path: "/admin/backup",
        shape: Shape::Raw,
    },
    Route {
        method: "POST",
        path: "/admin/database/check",
        shape: Shape::Strict(database_target_body),
    },
    Route {
        method: "POST",
        path: "/admin/database/migrate",
        shape: Shape::Strict(database_start_body),
    },
    Route {
        method: "POST",
        path: "/projects",
        shape: Shape::Strict(project_body),
    },
    Route {
        method: "PUT",
        path: "/projects/{id}",
        shape: Shape::Strict(project_update_body),
    },
    Route {
        method: "POST",
        path: "/projects/{id}/sync",
        shape: Shape::None,
    },
    Route {
        method: "POST",
        path: "/templates",
        shape: Shape::Strict(template_body),
    },
    Route {
        method: "PUT",
        path: "/templates/{id}",
        shape: Shape::Strict(template_body),
    },
    Route {
        method: "POST",
        path: "/templates/{id}/launch",
        shape: Shape::Strict(empty),
    },
    Route {
        method: "POST",
        path: "/template-groups",
        shape: Shape::Strict(template_group_body),
    },
    Route {
        method: "PUT",
        path: "/template-groups",
        shape: Shape::Strict(template_group_save_body),
    },
    Route {
        method: "PUT",
        path: "/template-groups/{id}",
        shape: Shape::Strict(template_group_body),
    },
    Route {
        method: "POST",
        path: "/templates/{id}/schedules",
        shape: Shape::Strict(schedule_body),
    },
    Route {
        method: "POST",
        path: "/workflows/{id}/schedules",
        shape: Shape::Strict(schedule_body),
    },
    Route {
        method: "POST",
        path: "/schedules/preview",
        shape: Shape::Strict(schedule_preview_body),
    },
    Route {
        method: "PUT",
        path: "/schedules/{id}",
        shape: Shape::Strict(schedule_body),
    },
    Route {
        method: "POST",
        path: "/schedules/{id}/enabled",
        shape: Shape::Strict(enabled_body),
    },
    Route {
        method: "POST",
        path: "/schedules/{id}/missed",
        shape: Shape::Strict(missed_body),
    },
    Route {
        method: "POST",
        path: "/service-accounts",
        shape: Shape::Strict(service_account_body),
    },
    Route {
        method: "POST",
        path: "/service-accounts/{id}/tokens",
        shape: Shape::Strict(token_body),
    },
    Route {
        method: "POST",
        path: "/workflows",
        shape: Shape::Strict(workflow_body),
    },
    Route {
        method: "PUT",
        path: "/workflows/{id}",
        shape: Shape::Strict(workflow_body),
    },
    Route {
        method: "POST",
        path: "/workflows/{id}/launch",
        shape: Shape::Strict(empty),
    },
    Route {
        method: "POST",
        path: "/workflow-jobs/{id}/cancel",
        shape: Shape::None,
    },
    Route {
        method: "POST",
        path: "/workflow-jobs/{id}/relaunch",
        shape: Shape::Strict(empty),
    },
    Route {
        method: "POST",
        path: "/hooks",
        shape: Shape::Strict(hook_body),
    },
    Route {
        method: "PUT",
        path: "/hooks/{id}",
        shape: Shape::Strict(hook_body),
    },
    Route {
        method: "POST",
        path: "/hooks/{id}/test",
        shape: Shape::None,
    },
    Route {
        method: "POST",
        path: "/hooks/{id}/{token}",
        shape: Shape::AnyJson,
    },
];

fn strict_routes() -> impl Iterator<Item = &'static Route> {
    ROUTES
        .iter()
        .filter(|route| matches!(route.shape, Shape::Strict(_)))
}

fn strict_body(route: &Route) -> Value {
    match route.shape {
        Shape::Strict(build) => build(),
        _ => Value::Null,
    }
}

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

fn source_files() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files: Vec<PathBuf> = std::fs::read_dir(root.join("src/features"))
        .expect("features directory")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path().join("routes.rs"))
        .filter(|path| path.is_file())
        .collect();
    files.push(root.join("src/http/mod.rs"));
    files
}

fn collect_routes(text: &str, found: &mut BTreeSet<(String, String)>) {
    let mut rest = text;
    while let Some(start) = rest.find(".route(") {
        let call = &rest[start + ".route(".len()..];
        let Some(open) = call.find('"') else { break };
        let after = &call[open + 1..];
        let Some(close) = after.find('"') else { break };
        let path = &after[..close];
        let args = &after[close + 1..];
        let mut depth = 1usize;
        let mut end = args.len();
        for (index, ch) in args.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = index;
                        break;
                    }
                }
                _ => {}
            }
        }
        let chain = &args[..end];
        for method in ["post", "put", "patch"] {
            if chain.contains(&format!("{method}(")) {
                found.insert((method.to_uppercase(), path.to_string()));
            }
        }
        rest = &args[end..];
    }
}

fn registered_body_routes() -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    for file in source_files() {
        let text = std::fs::read_to_string(&file).expect("route source");
        collect_routes(&text, &mut found);
    }
    found
}

fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        max_shrink_iters: 64,
        ..ProptestConfig::default()
    }
}

fn safe_key() -> impl Strategy<Value = String> {
    string_regex("[a-z][a-z0-9_]{0,10}").expect("key regex")
}

fn scalar() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|number| json!(number)),
        string_regex("[a-zA-Z0-9 ._-]{0,16}")
            .expect("string regex")
            .prop_map(Value::String),
    ]
}

fn json_value() -> impl Strategy<Value = Value> {
    prop_oneof![
        scalar(),
        proptest::collection::vec(scalar(), 0..3).prop_map(Value::Array),
        proptest::collection::btree_map(safe_key(), scalar(), 0..3)
            .prop_map(|map| Value::Object(map.into_iter().collect())),
    ]
}

fn non_object_value() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|number| json!(number)),
        string_regex("[ -~]{0,12}")
            .expect("string regex")
            .prop_map(Value::String),
        proptest::collection::vec(scalar(), 0..4).prop_map(Value::Array),
    ]
}

fn request_body(
    rt: &Runtime,
    app: &TestApp,
    cookie: &str,
    method: &str,
    path: &str,
    body: Vec<u8>,
) -> (StatusCode, Value, Vec<u8>) {
    let uri = format!("{ROUTE_PREFIX}{path}");
    let (status, bytes, _) = rt.block_on(call_raw_headers(
        &app.app,
        method,
        &uri,
        Some(cookie),
        &[("content-type", "application/json")],
        Some(body),
    ));
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value, bytes)
}

fn error_key(value: &Value) -> String {
    value["error"].as_str().unwrap_or_default().to_string()
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

#[test]
fn registry_matches_registered_routes() {
    let registered = registered_body_routes();
    let listed: BTreeSet<(String, String)> = ROUTES
        .iter()
        .map(|route| (route.method.to_string(), route.path.to_string()))
        .collect();
    let missing: Vec<_> = registered.difference(&listed).cloned().collect();
    let stale: Vec<_> = listed.difference(&registered).cloned().collect();
    assert!(
        missing.is_empty(),
        "routes with a body need an entry in ROUTES: {missing:?}"
    );
    assert!(
        stale.is_empty(),
        "ROUTES has entries that are gone: {stale:?}"
    );
    for route in ROUTES {
        if let Shape::Strict(_) = route.shape {
            let body = strict_body(route);
            assert!(
                body.is_object(),
                "fixture for {} {} must be an object",
                route.method,
                route.path
            );
        }
    }
    assert!(strict_routes().count() >= 40);
}

#[test]
fn strict_body_routes_reject_extra_top_level_keys() {
    let rt = runtime();
    let app = boot(&rt, "prop-extra-keys");
    let (cookie, _) = rt.block_on(app.sign_in());
    let count = strict_routes().count();
    let strategy = proptest::collection::vec((safe_key(), json_value()), count..=count);
    let mut runner = TestRunner::new(config(4));
    let app_ref = &app;
    let cookie_ref = &cookie;
    runner
        .run(&strategy, |pairs| {
            for (route, (key, value)) in strict_routes().zip(pairs) {
                let mut body = object(strict_body(route));
                let key = format!("zz_{key}");
                body.insert(key.clone(), value);
                let (status, reply, bytes) = request_body(
                    &rt,
                    app_ref,
                    cookie_ref,
                    route.method,
                    route.path,
                    Value::Object(body).to_string().into_bytes(),
                );
                prop_assert!(
                    status == StatusCode::BAD_REQUEST,
                    "{} {}",
                    route.method,
                    route.path
                );
                prop_assert!(
                    !error_key(&reply).is_empty(),
                    "no error key for {} {}: {}",
                    route.method,
                    route.path,
                    String::from_utf8_lossy(&bytes)
                );
                prop_assert!(
                    reply["vars"]["field"] == key.as_str(),
                    "unknown field not named for {} {}: {}",
                    route.method,
                    route.path,
                    reply
                );
            }
            Ok(())
        })
        .expect("every strict route rejects an extra key");
}

#[test]
fn strict_body_routes_reject_non_object_json() {
    let rt = runtime();
    let app = boot(&rt, "prop-non-object");
    let (cookie, _) = rt.block_on(app.sign_in());
    let mut runner = TestRunner::new(config(3));
    let app_ref = &app;
    let cookie_ref = &cookie;
    runner
        .run(&non_object_value(), |value| {
            for route in strict_routes() {
                let (status, reply, bytes) = request_body(
                    &rt,
                    app_ref,
                    cookie_ref,
                    route.method,
                    route.path,
                    value.to_string().into_bytes(),
                );
                prop_assert!(
                    status == StatusCode::BAD_REQUEST,
                    "{} {} accepted {value}: {}",
                    route.method,
                    route.path,
                    String::from_utf8_lossy(&bytes)
                );
                prop_assert!(!error_key(&reply).is_empty());
            }
            Ok(())
        })
        .expect("every strict route rejects a non-object body");
}

#[test]
fn strict_body_routes_reject_truncated_json() {
    let rt = runtime();
    let app = boot(&rt, "prop-truncated");
    let (cookie, _) = rt.block_on(app.sign_in());
    let count = strict_routes().count();
    let strategy = proptest::collection::vec(any::<usize>(), count..=count);
    let mut runner = TestRunner::new(config(3));
    let app_ref = &app;
    let cookie_ref = &cookie;
    runner
        .run(&strategy, |positions| {
            for (route, position) in strict_routes().zip(positions) {
                let body = strict_body(route).to_string();
                let cut = position % body.len();
                let truncated = body.as_bytes()[..cut].to_vec();
                let (status, reply, bytes) = request_body(
                    &rt,
                    app_ref,
                    cookie_ref,
                    route.method,
                    route.path,
                    truncated,
                );
                prop_assert!(
                    status == StatusCode::BAD_REQUEST,
                    "{} {} accepted a truncation at {cut}: {}",
                    route.method,
                    route.path,
                    String::from_utf8_lossy(&bytes)
                );
                prop_assert!(!error_key(&reply).is_empty());
            }
            Ok(())
        })
        .expect("every strict route rejects a truncated body");
}

fn read_only_settings(value: &Value) -> Vec<(String, Value)> {
    vec![
        (
            "ldap.bind_password_set".into(),
            value["ldap"]["bind_password_set"].clone(),
        ),
        (
            "proxy.password_set".into(),
            value["proxy"]["password_set"].clone(),
        ),
        (
            "proxy.unsupported_env".into(),
            value["proxy"]["unsupported_env"].clone(),
        ),
        (
            "llm.api_key_set".into(),
            value["llm"]["api_key_set"].clone(),
        ),
    ]
}

fn read_only_body(bitmask: u32, values: &[Value]) -> Map<String, Value> {
    let mut body = object(json!({"ldap": {}, "proxy": {}}));
    if bitmask & 1 != 0 {
        body["ldap"]["bind_password_set"] = values[0].clone();
    }
    if bitmask & 2 != 0 {
        body["proxy"]["password_set"] = values[1].clone();
    }
    if bitmask & 4 != 0 {
        body["proxy"]["unsupported_env"] = values[2].clone();
    }
    if bitmask & 8 != 0 {
        body.insert("llm".into(), json!({"api_key_set": values[3].clone()}));
    }
    body
}

#[test]
fn settings_read_only_keys_do_not_change_stored_values() {
    let rt = runtime();
    let app = boot(&rt, "prop-settings-read-only");
    let (cookie, _) = rt.block_on(app.sign_in());
    let before = rt.block_on(app.call("GET", "/api/settings", Some(&cookie), None, None));
    assert_eq!(before.0, StatusCode::OK, "{}", before.1);
    let stored = read_only_settings(&before.1);
    let strategy = (
        any::<u32>(),
        proptest::collection::vec(json_value(), 4),
        100u64..100_001u64,
    );
    let mut runner = TestRunner::new(config(12));
    let app_ref = &app;
    let cookie_ref = &cookie;
    let stored_ref = &stored;
    runner
        .run(&strategy, |(bits, values, lines)| {
            let mut body = read_only_body(bits, &values);
            body.insert("runner".into(), json!("local"));
            body.insert("job_timeout_secs".into(), json!(60));
            body.insert("job_output_lines".into(), json!(lines));
            let (status, _reply) = rt.block_on(app_ref.call(
                "PUT",
                "/api/settings",
                Some(cookie_ref),
                None,
                Some(Value::Object(body)),
            ));
            prop_assert_eq!(status, StatusCode::OK);
            let after =
                rt.block_on(app_ref.call("GET", "/api/settings", Some(cookie_ref), None, None));
            prop_assert_eq!(after.0, StatusCode::OK);
            prop_assert_eq!(read_only_settings(&after.1), stored_ref.clone());
            prop_assert_eq!(after.1["job_output_lines"].as_u64(), Some(lines));
            Ok(())
        })
        .expect("read-only settings keys never change stored values");
}

fn settings_write(
    rt: &Runtime,
    app: &TestApp,
    cookie: &str,
    lines: u64,
    timeout: u64,
) -> (StatusCode, Value) {
    rt.block_on(app.call(
        "PUT",
        "/api/settings",
        Some(cookie),
        None,
        Some(json!({
            "ldap": {},
            "proxy": {},
            "runner": "local",
            "job_timeout_secs": timeout,
            "job_output_lines": lines
        })),
    ))
}

#[test]
fn settings_ranges_accept_inside_and_reject_outside() {
    let rt = runtime();
    let app = boot(&rt, "prop-settings-ranges");
    let (cookie, _) = rt.block_on(app.sign_in());
    let initial = rt.block_on(app.call("GET", "/api/settings", Some(&cookie), None, None));
    assert_eq!(initial.0, StatusCode::OK, "{}", initial.1);
    let line_strategy = prop_oneof![
        Just(0u64),
        Just(99u64),
        Just(100u64),
        Just(101u64),
        Just(99_999u64),
        Just(100_000u64),
        Just(100_001u64),
        0u64..200_000u64,
    ];
    let timeout_strategy = prop_oneof![
        Just(29u64),
        Just(30u64),
        Just(31u64),
        Just(86_399u64),
        Just(86_400u64),
        Just(86_401u64),
        0u64..100_000u64,
    ];
    let mut runner = TestRunner::new(config(20));
    let app_ref = &app;
    let cookie_ref = &cookie;
    runner
        .run(
            &(line_strategy, timeout_strategy),
            |(line_candidate, timeout_candidate)| {
                let before =
                    rt.block_on(app_ref.call("GET", "/api/settings", Some(cookie_ref), None, None));
                prop_assert_eq!(before.0, StatusCode::OK);
                let current_lines = before.1["job_output_lines"].as_u64().expect("line limit");
                let current_timeout = before.1["job_timeout_secs"].as_u64().expect("timeout");
                let (status, reply) =
                    settings_write(&rt, app_ref, cookie_ref, line_candidate, timeout_candidate);
                let lines_ok = line_candidate == 0 || (100..=100_000).contains(&line_candidate);
                let timeout_ok = (30..=86_400).contains(&timeout_candidate);
                prop_assert_eq!(
                    status,
                    if lines_ok && timeout_ok {
                        StatusCode::OK
                    } else {
                        StatusCode::BAD_REQUEST
                    },
                    "lines {} timeout {}: {}",
                    line_candidate,
                    timeout_candidate,
                    reply
                );
                if !(lines_ok && timeout_ok) {
                    prop_assert!(!error_key(&reply).is_empty());
                }
                let after =
                    rt.block_on(app_ref.call("GET", "/api/settings", Some(cookie_ref), None, None));
                prop_assert_eq!(after.0, StatusCode::OK);
                let (expected_lines, expected_timeout) = if lines_ok && timeout_ok {
                    (
                        if line_candidate == 0 {
                            current_lines
                        } else {
                            line_candidate
                        },
                        timeout_candidate,
                    )
                } else {
                    (current_lines, current_timeout)
                };
                prop_assert_eq!(after.1["job_output_lines"].as_u64(), Some(expected_lines));
                prop_assert_eq!(after.1["job_timeout_secs"].as_u64(), Some(expected_timeout));
                Ok(())
            },
        )
        .expect("settings limits accept the range and reject the rest");
}

#[test]
fn proxy_urls_must_be_http_or_https_with_a_host() {
    let rt = runtime();
    let app = boot(&rt, "prop-proxy-url");
    let (cookie, _) = rt.block_on(app.sign_in());
    let scheme = prop_oneof![
        Just("http"),
        Just("https"),
        Just("ftp"),
        Just("socks5"),
        Just("file"),
        Just(""),
    ];
    let host = string_regex("[a-z0-9.:-]{0,20}").expect("host regex");
    let mut runner = TestRunner::new(config(16));
    let app_ref = &app;
    let cookie_ref = &cookie;
    runner
        .run(&(scheme, host), |(scheme, host)| {
            let url = if scheme.is_empty() {
                host.clone()
            } else {
                format!("{scheme}://{host}")
            };
            let (status, reply) = rt.block_on(app_ref.call(
                "PUT",
                "/api/settings",
                Some(cookie_ref),
                None,
                Some(json!({
                    "ldap": {},
                    "proxy": {"url": url},
                    "runner": "local",
                    "job_timeout_secs": 60
                })),
            ));
            let accepted = url.is_empty()
                || (matches!(scheme, "http" | "https")
                    && !host.is_empty()
                    && !host.starts_with(':'));
            if accepted {
                prop_assert!(status == StatusCode::OK, "{url}: {reply}");
                prop_assert_eq!(reply["proxy"]["url"].as_str(), Some(url.as_str()));
            } else {
                prop_assert!(status == StatusCode::BAD_REQUEST, "{url}: {reply}");
                prop_assert!(!error_key(&reply).is_empty());
            }
            Ok(())
        })
        .expect("only http and https proxy urls with a host pass");
}

fn extra_object() -> impl Strategy<Value = Value> {
    proptest::collection::btree_map(safe_key(), scalar(), 1..4)
        .prop_map(|map| Value::Object(map.into_iter().collect()))
}

#[test]
fn extra_vars_follow_the_prompt_rule() {
    let rt = runtime();
    let app = boot(&rt, "prop-extra-vars");
    let (cookie, team) = rt.block_on(app.sign_in());
    let plain = rt.block_on(app.call(
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "no-prompt", "tool": "shell", "spec": {"script": "echo ok"}})),
    ));
    assert_eq!(plain.0, StatusCode::CREATED, "{}", plain.1);
    let plain_id = plain.1["id"].as_str().expect("template id").to_string();
    let prompted = rt.block_on(app.call(
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "prompted",
            "tool": "shell",
            "spec": {"script": "echo ok"},
            "extra_vars": {"keep": "template"},
            "prompt_on_launch": true
        })),
    ));
    assert_eq!(prompted.0, StatusCode::CREATED, "{}", prompted.1);
    let prompted_id = prompted.1["id"].as_str().expect("template id").to_string();
    let mut runner = TestRunner::new(config(6));
    let app_ref = &app;
    let cookie_ref = &cookie;
    let team_ref = &team;
    runner
        .run(&extra_object(), |vars| {
            let count = rt.block_on(job_count(&app_ref.app, cookie_ref, team_ref));
            let (status, reply) = rt.block_on(app_ref.call(
                "POST",
                &format!("/api/templates/{plain_id}/launch"),
                Some(cookie_ref),
                Some(team_ref),
                Some(json!({"extra_vars": vars})),
            ));
            prop_assert_eq!(status, StatusCode::BAD_REQUEST);
            prop_assert_eq!(error_key(&reply), "prompt_on_launch_is_off");
            prop_assert_eq!(
                rt.block_on(job_count(&app_ref.app, cookie_ref, team_ref)),
                count
            );

            let (status, reply) = rt.block_on(app_ref.call(
                "POST",
                &format!("/api/templates/{prompted_id}/launch"),
                Some(cookie_ref),
                Some(team_ref),
                Some(json!({"extra_vars": vars})),
            ));
            prop_assert_eq!(status, StatusCode::ACCEPTED);
            let mut expected = object(json!({"keep": "template"}));
            for (key, value) in object(vars.clone()) {
                expected.insert(key, value);
            }
            prop_assert_eq!(
                reply["parameters"]["extra_vars"].clone(),
                Value::Object(expected)
            );
            prop_assert_eq!(reply["extra_vars"].clone(), vars);
            let job_id = reply["id"].as_str().expect("job id").to_string();
            let finished = rt.block_on(wait_for_job(&app_ref.app, cookie_ref, team_ref, &job_id));
            prop_assert_eq!(finished["status"].as_str(), Some("successful"));
            Ok(())
        })
        .expect("extra vars need the prompt and merge over the template");
}

fn whitespace() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            Just(" "),
            Just("\t"),
            Just("\n"),
            Just("\r"),
            Just("\u{00a0}"),
            Just("\u{2003}"),
            Just("\u{3000}"),
        ],
        1..8,
    )
    .prop_map(|parts| parts.concat())
}

#[test]
fn ansible_launch_without_inventory_is_rejected() {
    let rt = runtime();
    let app = boot(&rt, "prop-no-inventory");
    let (cookie, team) = rt.block_on(app.sign_in());
    let created = rt.block_on(app.call(
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "no-inventory",
            "tool": "ansible",
            "entrypoint": "site.yml",
            "prompt_on_launch": true
        })),
    ));
    assert_eq!(created.0, StatusCode::CREATED, "{}", created.1);
    let template_id = created.1["id"].as_str().expect("template id").to_string();
    let inventory = prop_oneof![
        Just(None),
        Just(Some(String::new())),
        whitespace().prop_map(Some),
    ];
    let credentials = prop_oneof![Just(None), Just(Some(Vec::<String>::new()))];
    let extras = prop_oneof![Just(json!({})), extra_object()];
    let strategy = (inventory, any::<bool>(), credentials, extras);
    let mut runner = TestRunner::new(config(10));
    let app_ref = &app;
    let cookie_ref = &cookie;
    let team_ref = &team;
    runner
        .run(
            &strategy,
            |(inventory, launch_with_options, credential_ids, extra_vars)| {
                let body = json!({
                    "extra_vars": extra_vars,
                    "inventory_id": inventory,
                    "credential_ids": credential_ids,
                    "launch_with_options": launch_with_options
                });
                let (status, reply) = rt.block_on(app_ref.call(
                    "POST",
                    &format!("/api/templates/{template_id}/launch"),
                    Some(cookie_ref),
                    Some(team_ref),
                    Some(body.clone()),
                ));
                prop_assert!(status == StatusCode::BAD_REQUEST, "{}: {reply}", body);
                prop_assert_eq!(error_key(&reply), "inventory_is_required");
                prop_assert_eq!(
                    rt.block_on(job_count(&app_ref.app, cookie_ref, team_ref)),
                    0
                );
                Ok(())
            },
        )
        .expect("an ansible launch without an inventory never creates a job");
}

#[test]
fn whitespace_playbook_paths_are_rejected() {
    let rt = runtime();
    let app = boot(&rt, "prop-empty-path");
    let (cookie, team) = rt.block_on(app.sign_in());
    let mut bases = Vec::new();
    for (tool, body) in [
        (
            "ansible",
            json!({"name": "path-ansible", "tool": "ansible", "entrypoint": "site.yml"}),
        ),
        (
            "opentofu",
            json!({"name": "path-opentofu", "tool": "opentofu", "entrypoint": "module"}),
        ),
        (
            "shell",
            json!({"name": "path-shell", "tool": "shell", "spec": {"script": "echo ok"}}),
        ),
    ] {
        let (status, created) = rt.block_on(app.call(
            "POST",
            "/api/templates",
            Some(&cookie),
            Some(&team),
            Some(body),
        ));
        assert_eq!(status, StatusCode::CREATED, "{tool}: {}", created);
        bases.push((
            tool,
            created["id"].as_str().expect("template id").to_string(),
            created["entrypoint"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        ));
    }
    let mut runner = TestRunner::new(config(6));
    let app_ref = &app;
    let cookie_ref = &cookie;
    let team_ref = &team;
    let bases_ref = &bases;
    runner
        .run(&whitespace(), |path| {
            for (tool, id, original) in bases_ref {
                let expected = match *tool {
                    "ansible" => "ansible_needs_a_playbook_as_the_entry",
                    "opentofu" => "opentofu_needs_a_module_directory",
                    _ => "shell_needs_a_path_or_spec_script",
                };
                let create = json!({"name": "path-new", "tool": tool, "entrypoint": path});
                let (status, reply) = rt.block_on(app_ref.call(
                    "POST",
                    "/api/templates",
                    Some(cookie_ref),
                    Some(team_ref),
                    Some(create),
                ));
                prop_assert!(status == StatusCode::BAD_REQUEST, "{tool}: {reply}");
                prop_assert_eq!(error_key(&reply), expected);

                let update = json!({"name": "path-kept", "tool": tool, "entrypoint": path});
                let (status, reply) = rt.block_on(app_ref.call(
                    "PUT",
                    &format!("/api/templates/{id}"),
                    Some(cookie_ref),
                    Some(team_ref),
                    Some(update),
                ));
                prop_assert!(status == StatusCode::BAD_REQUEST, "{tool}: {reply}");
                prop_assert_eq!(error_key(&reply), expected);

                let (status, stored) = rt.block_on(app_ref.call(
                    "GET",
                    &format!("/api/templates/{id}"),
                    Some(cookie_ref),
                    Some(team_ref),
                    None,
                ));
                prop_assert!(status == StatusCode::OK, "{tool}: {stored}");
                prop_assert_eq!(
                    stored["entrypoint"].as_str().unwrap_or_default(),
                    original.as_str()
                );
            }
            Ok(())
        })
        .expect("a whitespace path never becomes an entrypoint");
}

#[test]
fn template_group_positions_respect_the_range() {
    let rt = runtime();
    let app = boot(&rt, "prop-group-positions");
    let (cookie, team) = rt.block_on(app.sign_in());
    let max = i64::from(i32::MAX);
    let strategy = prop_oneof![
        Just(0i64),
        Just(1i64),
        Just(max - 1),
        Just(max),
        Just(max + 1),
        Just(-1i64),
        Just(i64::MIN),
        Just(i64::MAX),
        any::<i64>(),
    ];
    let counter = std::cell::Cell::new(0u64);
    let mut runner = TestRunner::new(config(12));
    let app_ref = &app;
    let cookie_ref = &cookie;
    let team_ref = &team;
    runner
        .run(&strategy, |position| {
            let index = counter.get() + 1;
            counter.set(index);
            let (status, reply) = rt.block_on(app_ref.call(
                "POST",
                "/api/template-groups",
                Some(cookie_ref),
                Some(team_ref),
                Some(json!({"name": format!("position-{index}"), "position": position})),
            ));
            if (0..=max).contains(&position) {
                prop_assert!(status == StatusCode::CREATED, "{position}: {reply}");
                prop_assert_eq!(reply["position"].as_i64(), Some(position));
            } else {
                prop_assert!(status == StatusCode::BAD_REQUEST, "{position}: {reply}");
                prop_assert_eq!(error_key(&reply), "position_is_out_of_range");
            }
            Ok(())
        })
        .expect("template group positions stay in the signed 32 bit range");
}
