#![cfg(feature = "test-helpers")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "the test uses fixed fixture fields and long arrange blocks"
)]

use axum::http::StatusCode;
use serde_json::json;

#[path = "common/mod.rs"]
mod common;

use crate::common::call_cookie as call;

use crate::common::*;

#[tokio::test(flavor = "multi_thread")]
async fn static_inventory_parses_once_and_follows_a_body_change() {
    let harness = TestApp::boot("inventory-parse-cache", Options::default());
    let app = harness.app.clone();
    let (status, me, cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "admin", "password": ADMIN_PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let cookie = cookie.expect("session cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let body = "[web]\n\
web-01 ansible_host=10.0.0.1\n\
web-02 ansible_host=10.0.0.2\n\
\n\
[db]\n\
db-01 ansible_host=10.0.0.11\n";
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Cached hosts", "body": body})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();

    koreograf::clear_inventory_cache(&harness.state);
    koreograf::reset_inventory_parse_count();

    let mut inventory_total = 0;
    for _ in 0..2 {
        let (status, listed, _) = call(
            &app,
            "GET",
            "/api/inventories",
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{listed}");
        let rows = listed.as_array().unwrap();
        inventory_total = rows.len();
        let summary = rows.iter().find(|item| item["id"] == id).unwrap();
        assert_eq!(summary["host_count"], 3);
        assert_eq!(summary["group_count"], 2);
    }
    for _ in 0..2 {
        let (status, page, _) = call(
            &app,
            "GET",
            &format!("/api/inventories/{id}/hosts"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert_eq!(page["total"], 3);
    }
    assert_eq!(koreograf::inventory_parse_count(), inventory_total);

    let changed = "[web]\n\
web-01 ansible_host=10.0.0.1\n\
web-03 ansible_host=10.0.0.3\n\
\n\
[db]\n\
db-01 ansible_host=10.0.0.11\n";
    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Cached hosts", "body": changed})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["host_count"], 3);

    let (status, page, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/hosts"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let names: Vec<&str> = page["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|host| host["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"web-03"), "{page}");
    assert!(!names.contains(&"web-02"), "{page}");
}
