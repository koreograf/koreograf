#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::http::StatusCode;
use proptest::prelude::*;
use proptest::test_runner::{Config as ProptestConfig, TestRunner};
use serde_json::{json, Value};
use tokio::runtime::Runtime;

use crate::common::{call_bearer_team, call_raw_headers, Options, TestApp};
use crate::route_table::{Route, ROUTES};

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
                for method in ["GET", "HEAD", "OPTIONS"] {
                    let (status, reply) = rt.block_on(call_bearer_team(
                        &app_ref.app,
                        method,
                        &target,
                        secret_ref,
                        Some(team_ref),
                        None,
                    ));
                    let protected = route.path.ends_with("/admin/backup")
                        || route.path.ends_with("/runner/preflight");
                    if protected {
                        prop_assert_eq!(
                            status,
                            StatusCode::FORBIDDEN,
                            "{} {} reads protected state",
                            method,
                            route.path
                        );
                    } else {
                        prop_assert_ne!(
                            error_key(&reply),
                            "token_is_read_only",
                            "{} {} must stay readable: {} {}",
                            method,
                            route.path,
                            status,
                            reply
                        );
                    }
                }
            }
            Ok(())
        })
        .expect("a read token never writes");
}
