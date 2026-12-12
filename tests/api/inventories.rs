use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use serde_json::{json, Value};

use crate::common::call_cookie as call;

use crate::common::*;

#[tokio::test(flavor = "multi_thread")]
async fn inventory_hosts_page_search_and_filter() {
    let harness = TestApp::boot("host-page", Options::default());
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

    let body = "[web]\n\
web-01 ansible_host=10.0.0.1 role=frontend\n\
web-02 ansible_host=10.0.0.2 role=frontend\n\
web-03 ansible_host=10.0.0.3 role=frontend\n\
\n\
[db]\n\
db-01 ansible_host=10.0.0.11 role=database\n\
db-02 ansible_host=10.0.0.12 role=database\n\
\n\
[cache]\n\
cache-01 ansible_host=10.0.0.42 role=cache\n";
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Paged hosts", "body": body})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["host_count"], 6);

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
    let summary = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap();
    assert!(summary.get("hosts").is_none(), "{summary}");
    assert!(summary.get("body").is_none(), "{summary}");
    assert_eq!(summary["host_count"], 6);
    assert_eq!(summary["group_count"], 3);
    assert_eq!(summary["source_count"], 1);
    assert!(summary["sources"]
        .as_array()
        .unwrap()
        .iter()
        .all(|source| source.get("body").is_none()));

    let (status, detail, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert!(detail.get("hosts").is_none(), "{detail}");
    assert!(detail.get("body").is_none(), "{detail}");
    assert!(detail["sources"]
        .as_array()
        .unwrap()
        .iter()
        .all(|source| source.get("body").is_none()));

    let source_id = detail["sources"][0]["id"].as_str().unwrap();
    let (status, source, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/sources/{source_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{source}");
    assert!(source["body"].as_str().unwrap_or("").contains("web-01"));
    assert_eq!(source["host_count"], 6);

    let hosts_url = |query: &str| format!("/api/inventories/{id}/hosts{query}");
    let (status, first, _) = call(
        &app,
        "GET",
        &hosts_url(""),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["total"], 6);
    assert_eq!(first["page"], 1);
    assert_eq!(first["page_size"], 50);
    assert_eq!(first["hosts"].as_array().unwrap().len(), 6);
    assert_eq!(first["groups"], json!(["cache", "db", "web"]));

    let (status, second, _) = call(
        &app,
        "GET",
        &hosts_url("?page=2&page_size=2"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["total"], 6);
    assert_eq!(second["page"], 2);
    assert_eq!(second["hosts"][0]["name"], "db-02");
    assert_eq!(second["hosts"][1]["name"], "web-01");
    assert_eq!(second["hosts"].as_array().unwrap().len(), 2);

    let (status, beyond, _) = call(
        &app,
        "GET",
        &hosts_url("?page=4&page_size=2"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{beyond}");
    assert_eq!(beyond["total"], 6);
    assert_eq!(beyond["page"], 4);
    assert_eq!(beyond["hosts"], json!([]));

    let (status, huge, _) = call(
        &app,
        "GET",
        &hosts_url("?page=18446744073709551615&page_size=2"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{huge}");
    assert_eq!(huge["total"], 6);
    assert_eq!(huge["hosts"], json!([]));

    let (status, zero, _) = call(
        &app,
        "GET",
        &hosts_url("?page=0"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{zero}");
    assert_eq!(zero["page"], 1);
    assert_eq!(zero["hosts"].as_array().unwrap().len(), 6);

    let (status, capped, _) = call(
        &app,
        "GET",
        &hosts_url("?limit=5000"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{capped}");
    assert_eq!(capped["page_size"], 200);

    let (status, offset, _) = call(
        &app,
        "GET",
        &hosts_url("?offset=4&limit=2"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{offset}");
    assert_eq!(offset["page"], 3);
    assert_eq!(offset["hosts"][0]["name"], "web-02");
    assert_eq!(offset["hosts"].as_array().unwrap().len(), 2);

    let (status, search, _) = call(
        &app,
        "GET",
        &hosts_url("?search=web"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{search}");
    assert_eq!(search["total"], 3);
    assert!(search["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .all(|host| host["name"].as_str().unwrap().starts_with("web-")));

    let (status, address, _) = call(
        &app,
        "GET",
        &hosts_url("?search=10.0.0.42"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{address}");
    assert_eq!(address["total"], 1);
    assert_eq!(address["hosts"][0]["name"], "cache-01");

    let (status, variable, _) = call(
        &app,
        "GET",
        &hosts_url("?search=database"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{variable}");
    assert_eq!(variable["total"], 2);

    let (status, grouped, _) = call(
        &app,
        "GET",
        &hosts_url("?group=db"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{grouped}");
    assert_eq!(grouped["total"], 2);
    assert!(grouped["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .all(|host| host["groups"] == json!(["db"])));

    let (status, combined, _) = call(
        &app,
        "GET",
        &hosts_url("?group=web&search=web-02"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{combined}");
    assert_eq!(combined["total"], 1);

    let (status, empty, _) = call(
        &app,
        "GET",
        &hosts_url("?search=missing"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty["total"], 0);
    assert_eq!(empty["hosts"], json!([]));

    let (status, reversed, _) = call(
        &app,
        "GET",
        &hosts_url("?sort=-name&page_size=1"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reversed}");
    assert_eq!(reversed["hosts"][0]["name"], "web-03");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn inventory_host_and_group_details_include_effective_variables() {
    let harness = TestApp::boot("host-details", Options::default());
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

    let body = "\
[all:vars]\n\
ansible_user=ansible\n\
\n\
[app:children]\n\
web\n\
\n\
[app:vars]\n\
app_port=1\n\
\n\
[web:vars]\n\
http_port=8080\n\
\n\
[web]\n\
web-01 ansible_host=10.0.0.1\n\
web-02 ansible_host=10.0.0.2\n";
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Host details", "body": body})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    let source_id = created["sources"][0]["id"].as_str().unwrap().to_string();

    let (status, groups, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/groups"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{groups}");
    assert_eq!(groups["total"], 3);
    assert_eq!(groups["groups"][0]["name"], "all");
    assert_eq!(groups["groups"][0]["host_count"], 2);
    let app_group = groups["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["name"] == "app")
        .unwrap();
    assert_eq!(app_group["children"], json!(["web"]));
    assert_eq!(app_group["vars"]["app_port"], "1");
    assert_eq!(app_group["host_count"], 2);
    let web_group = groups["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["name"] == "web")
        .unwrap();
    assert_eq!(web_group["vars"]["http_port"], "8080");
    assert_eq!(web_group["host_count"], 2);

    let (status, group, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/groups/web?page=2&page_size=1"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{group}");
    assert_eq!(group["name"], "web");
    assert_eq!(group["parents"], json!(["app"]));
    assert_eq!(group["total"], 2);
    assert_eq!(group["page"], 2);
    assert_eq!(group["hosts"].as_array().unwrap().len(), 1);
    assert_eq!(group["hosts"][0]["name"], "web-02");

    let (status, host, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/hosts/web-01"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{host}");
    assert_eq!(host["name"], "web-01");
    assert_eq!(host["groups"], json!(["all", "app", "web"]));
    assert_eq!(host["source"]["id"], source_id);
    assert_eq!(host["source"]["kind"], "ini");
    let vars = host["vars"].as_array().unwrap();
    let find = |name: &str| vars.iter().find(|item| item["name"] == name).unwrap();
    assert_eq!(find("ansible_host")["value"], "10.0.0.1");
    assert_eq!(find("ansible_host")["origin"], "host");
    assert_eq!(find("http_port")["origin"], "web");
    assert_eq!(find("app_port")["origin"], "app");
    assert_eq!(find("ansible_user")["value"], "ansible");
    assert_eq!(find("ansible_user")["origin"], "all");
    assert!(host["netbox_id"].is_null());
    assert!(host["netbox_url"].is_null());

    let (status, missing_host, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/hosts/missing"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing_host}");
    let (status, missing_group, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/groups/missing"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing_group}");

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        None,
        Some(json!({
            "username": "detail-viewer",
            "password": "viewer-pass",
            "display_name": "Detail viewer"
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
        Some(json!({"username": "detail-viewer", "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, viewer_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "detail-viewer", "password": "viewer-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let viewer_cookie = viewer_cookie.expect("viewer cookie");
    for path in [
        format!("/api/inventories/{id}/hosts/web-01"),
        format!("/api/inventories/{id}/groups"),
        format!("/api/inventories/{id}/groups/web"),
    ] {
        let (status, body, _) =
            call(&app, "GET", &path, Some(&viewer_cookie), Some(&team), None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn inventory_groups_page_search_and_child_lists() {
    let harness = TestApp::boot("group-page", Options::default());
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

    let body = "\
[all:children]\n\
big\n\
\n\
[big:children]\n\
child-1\n\
child-2\n\
child-3\n\
child-4\n\
child-5\n\
\n\
[child-1]\n\
host-1\n\
\n\
[child-2]\n\
host-2\n";
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Group pages", "body": body})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();

    let (status, first, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/groups?page=1&page_size=2"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["page"], 1);
    assert_eq!(first["page_size"], 2);
    assert_eq!(first["groups"].as_array().unwrap().len(), 2);
    assert!(first["total"].as_u64().unwrap() > 2);

    let (status, found, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/groups?search=big"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["total"], 1);
    assert_eq!(found["groups"][0]["name"], "big");

    let (status, group, _) = call(
        &app,
        "GET",
        &format!(
            "/api/inventories/{id}/groups/big?children_page=2&children_page_size=2&children_search=child"
        ),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{group}");
    assert_eq!(group["children_total"], 5);
    assert_eq!(group["children_matching"], 5);
    assert_eq!(group["children_page"], 2);
    assert_eq!(group["children_page_size"], 2);
    assert_eq!(group["children"], json!(["child-3", "child-4"]));
    assert!(group["group_total"].as_u64().unwrap() >= 7);

    let (status, filtered, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/groups/big?children_search=child-1"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{filtered}");
    assert_eq!(filtered["children_matching"], 1);
    assert_eq!(filtered["children"], json!(["child-1"]));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn inventory_sources_can_be_edited_and_inventories_renamed() {
    let harness = TestApp::boot("source-edit", Options::default());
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

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        None,
        Some(json!({
            "username": "source-viewer",
            "password": "viewer-pass",
            "display_name": "Source viewer"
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
        Some(json!({"username": "source-viewer", "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mock = axum::Router::new().route("/api/dcim/devices/", axum::routing::get(nb_editable));
    tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });
    let (status, credential, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Edit NetBox",
            "kind": "netbox",
            "secret": {"token": "secret-token", "url": format!("http://{addr}")}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{credential}");
    let credential_id = credential["id"].as_str().unwrap().to_string();

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "NetBox edit",
            "credential_id": credential_id,
            "group_by": ["sites"],
            "query_filters": ["status=active"],
            "virtual_machines": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let inventory_id = created["id"].as_str().unwrap().to_string();
    let source_id = created["sources"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(created["host_count"], 1);
    assert!(created["sources"][0]["body"]
        .as_str()
        .unwrap_or("")
        .contains("sites_berlin"));

    let (status, edited, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Edited NetBox",
            "credential_id": credential_id,
            "group_by": ["site"],
            "query_filters": ["status=planned"],
            "validate_certs": true,
            "ca_file": "/no/such/koreograf-ca.pem",
            "virtual_machines": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    assert_eq!(edited["sources"][0]["id"], source_id);
    assert_eq!(edited["sources"][0]["name"], "Edited NetBox");
    assert_eq!(edited["sources"][0]["source"]["group_by"], json!(["site"]));
    assert!(edited["sources"][0]["source"].get("ca_file").is_none());
    assert_eq!(
        edited["sources"][0]["source"]["query"],
        json!([["status", "planned"]])
    );
    assert!(edited["sources"][0]["body"]
        .as_str()
        .unwrap_or("")
        .contains("site_berlin"));
    assert!(edited["sources"][0]["body"]
        .as_str()
        .unwrap_or("")
        .contains("web-2"));
    assert_eq!(edited["host_count"], 2);
    assert_eq!(edited["sync"]["ok"], true);
    assert_eq!(edited["sync"]["before"], 1);
    assert_eq!(edited["sync"]["after"], 2);
    assert!(!edited.to_string().contains("secret-token"));

    let (status, stored, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{inventory_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stored}");
    assert_eq!(stored["sources"][0]["id"], source_id);
    assert_eq!(stored["sources"][0]["name"], "Edited NetBox");
    assert_eq!(stored["sources"][0]["source"]["group_by"], json!(["site"]));

    let (status, foreign, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"path": "inventory/hosts.ini"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{foreign}");
    assert_eq!(foreign["error"], "json_field_is_not_supported");
    assert_eq!(foreign["vars"]["field"], "path");

    let (status, renamed, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Renamed inventory"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["name"], "Renamed inventory");
    assert_eq!(renamed["sources"][0]["id"], source_id);

    let (status, _, viewer_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "source-viewer", "password": "viewer-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let viewer_cookie = viewer_cookie.expect("viewer cookie");
    let (status, forbidden, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}"),
        Some(&viewer_cookie),
        Some(&team),
        Some(json!({"name": "Not allowed"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{forbidden}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn netbox_sources_follow_the_credential_address() {
    let harness = TestApp::boot_sqlite("netbox-credential-url", Options::default());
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
    let cookie = cookie.expect("session cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (first, first_hits) = netbox_mock().await;
    let (second, second_hits) = netbox_mock().await;

    let (status, credential, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "NetBox address",
            "kind": "netbox",
            "secret": {"token": "secret-token", "url": first}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{credential}");
    let credential_id = credential["id"].as_str().unwrap().to_string();

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Credential address",
            "credential_id": credential_id,
            "query_filters": ["status=active"],
            "virtual_machines": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["sources"][0]["credential_id"], credential_id);
    assert!(created["sources"][0]["source"]
        .get("api_endpoint")
        .is_none());
    assert!(!created.to_string().contains("secret-token"));
    assert!(!created.to_string().contains("secret_blob"));
    assert_eq!(
        first_hits.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "{created}"
    );
    let inventory_id = created["id"].as_str().unwrap().to_string();
    let source_id = created["sources"][0]["id"].as_str().unwrap().to_string();

    let (status, rotated, _) = call(
        &app,
        "PUT",
        &format!("/api/credentials/{credential_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "NetBox address", "secret": {"url": second}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    assert_eq!(rotated["fields"]["url"], second);
    assert!(!rotated.to_string().contains("secret-token"));

    let (status, synced, _) = call(
        &app,
        "POST",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}/sync"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{synced}");
    assert_eq!(
        second_hits.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "{synced}"
    );
    assert_eq!(
        first_hits.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "{synced}"
    );

    {
        let db = state.db().unwrap();
        let source_json: String = db
            .query_row(
                "SELECT source_json FROM inventory_sources WHERE id = ?1",
                [&source_id],
                |row| row.get(0),
            )
            .unwrap();
        let mut value: Value = serde_json::from_str(&source_json).unwrap();
        value["api_endpoint"] = json!(first);
        db.execute(
            "UPDATE inventory_sources SET source_json = ?2 WHERE id = ?1",
            rusqlite::params![source_id, value.to_string()],
        )
        .unwrap();
    }
    let (status, legacy, _) = call(
        &app,
        "POST",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}/sync"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{legacy}");
    assert_eq!(
        second_hits.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "{legacy}"
    );
    assert_eq!(
        first_hits.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "{legacy}"
    );

    let (status, mismatch, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Wrong address",
            "credential_id": credential_id,
            "api_endpoint": first,
            "virtual_machines": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{mismatch}");
    assert_eq!(mismatch["error"], "netbox_endpoint_must_match_credential");
    assert_eq!(
        second_hits.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "{mismatch}"
    );

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let before = listed.as_array().unwrap().len();
    let (status, token_only, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Token shortcut",
            "api_endpoint": second,
            "token": "secret-token",
            "virtual_machines": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{token_only}");
    assert_eq!(token_only["error"], "netbox_token_needs_a_credential");
    let (status, missing, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "No credential", "virtual_machines": false})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{missing}");
    assert_eq!(missing["error"], "netbox_credential_is_required");
    let (status, listed_again, _) = call(
        &app,
        "GET",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed_again}");
    assert_eq!(listed_again.as_array().unwrap().len(), before);
    assert!(!listed_again.to_string().contains("secret-token"));
    assert!(!listed_again.to_string().contains("secret_blob"));

    let (status, stored, _) = call(
        &app,
        "GET",
        &format!("/api/credentials/{credential_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stored}");
    assert!(!stored.to_string().contains("secret-token"));
    assert!(!stored.to_string().contains("secret_blob"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn netbox_credentials_without_a_url_cannot_reach_another_endpoint() {
    let harness = TestApp::boot_sqlite("netbox-no-url", Options::default());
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
    let cookie = cookie.expect("session cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "operator",
            "display_name": "operator",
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
        Some(json!({"username": "operator", "role": "operator"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, operator_me, operator_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "operator", "password": "operator-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{operator_me}");
    let operator_cookie = operator_cookie.expect("operator cookie");

    let (first, first_hits) = netbox_mock().await;
    let (second, second_hits) = netbox_mock().await;

    let (status, legacy, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Legacy token",
            "kind": "github",
            "secret": {"token": "legacy-token"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{legacy}");
    let legacy_id = legacy["id"].as_str().unwrap().to_string();
    {
        let db = state.db().unwrap();
        let changed = db
            .execute(
                "UPDATE credentials SET kind = 'netbox' WHERE id = ?1",
                [&legacy_id],
            )
            .unwrap();
        assert_eq!(changed, 1);
    }

    let (status, missing, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "No address",
            "kind": "netbox",
            "secret": {"token": "secret-token"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{missing}");
    assert_eq!(missing["error"], "netbox_needs_an_address");

    let (status, valid, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Valid NetBox",
            "kind": "netbox",
            "secret": {"token": "secret-token", "url": first}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{valid}");
    let valid_id = valid["id"].as_str().unwrap().to_string();

    let (status, cleared, _) = call(
        &app,
        "PUT",
        &format!("/api/credentials/{valid_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Valid NetBox", "secret": {"url": ""}})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{cleared}");
    assert_eq!(cleared["error"], "netbox_needs_an_address");

    let (status, denied_create, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&operator_cookie),
        Some(&team),
        Some(json!({
            "name": "Foreign NetBox",
            "sources": [{
                "kind": "netbox",
                "credential_id": legacy_id,
                "api_endpoint": second
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{denied_create}");
    assert_eq!(denied_create["error"], "netbox_needs_an_address");

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&operator_cookie),
        Some(&team),
        Some(json!({
            "name": "Bound NetBox",
            "sources": [{
                "kind": "netbox",
                "credential_id": valid_id,
                "api_endpoint": first,
                "virtual_machines": false
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(
        first_hits.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "{created}"
    );
    let inventory_id = created["id"].as_str().unwrap().to_string();
    let source_id = created["sources"][0]["id"].as_str().unwrap().to_string();

    let (status, denied_add, _) = call(
        &app,
        "POST",
        &format!("/api/inventories/{inventory_id}/sources"),
        Some(&operator_cookie),
        Some(&team),
        Some(json!({
            "kind": "netbox",
            "credential_id": legacy_id,
            "api_endpoint": second
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{denied_add}");
    assert_eq!(denied_add["error"], "netbox_needs_an_address");

    let (status, denied_update, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}"),
        Some(&operator_cookie),
        Some(&team),
        Some(json!({"credential_id": legacy_id, "api_endpoint": second})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{denied_update}");
    assert_eq!(denied_update["error"], "netbox_needs_an_address");

    let (status, denied_test, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox/test",
        Some(&operator_cookie),
        Some(&team),
        Some(json!({"credential_id": legacy_id, "api_endpoint": second})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{denied_test}");
    assert_eq!(denied_test["error"], "netbox_needs_an_address");
    assert_eq!(
        second_hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "{denied_test}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn netbox_credentials_without_a_source_are_disabled() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-netbox-disabled-{nanos}"));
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
    let cookie = cookie.expect("session cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, legacy, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Orphan token",
            "kind": "github",
            "secret": {"token": "orphan-token"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{legacy}");
    let legacy_id = legacy["id"].as_str().unwrap().to_string();
    {
        let db = state.db().unwrap();
        db.execute(
            "UPDATE credentials SET kind = 'netbox' WHERE id = ?1",
            [&legacy_id],
        )
        .unwrap();
    }
    drop(app);
    drop(state);

    let state = koreograf::boot(config(&dir, &Options::default())).unwrap();
    let app = koreograf::router(state.clone());
    {
        let db = state.db().unwrap();
        let disabled: i64 = db
            .query_row(
                "SELECT disabled FROM credentials WHERE id = ?1",
                [&legacy_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(disabled, 1);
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
    let cookie = cookie.expect("session cookie");
    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert!(!listed
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["id"] == legacy_id));

    let (status, denied, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox/test",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "credential_id": legacy_id,
            "api_endpoint": "http://127.0.0.1:9"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{denied}");
    assert_eq!(denied["error"], "netbox_credential_is_disabled");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn netbox_source_update_can_switch_the_credential() {
    let harness = TestApp::boot("netbox-switch", Options::default());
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

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "operator",
            "display_name": "operator",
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
        Some(json!({"username": "operator", "role": "operator"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, operator_me, operator_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "operator", "password": "operator-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{operator_me}");
    let operator_cookie = operator_cookie.expect("operator cookie");

    let (first, first_seen) = netbox_mock_recording().await;
    let (second, second_seen) = netbox_mock_recording().await;

    let (status, shared, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Shared NetBox",
            "kind": "netbox",
            "secret": {"token": "shared-token", "url": first}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{shared}");
    let shared_id = shared["id"].as_str().unwrap().to_string();

    let (status, private, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Private NetBox",
            "kind": "netbox",
            "secret": {"token": "private-token", "url": second}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{private}");
    let private_id = private["id"].as_str().unwrap().to_string();

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Switch source",
            "sources": [{
                "kind": "netbox",
                "credential_id": shared_id,
                "virtual_machines": false
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(
        first_seen.lock().unwrap().last().map(String::as_str),
        Some("Token shared-token")
    );
    let inventory_id = created["id"].as_str().unwrap().to_string();
    let source_id = created["sources"][0]["id"].as_str().unwrap().to_string();

    let (status, edited, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}"),
        Some(&operator_cookie),
        Some(&team),
        Some(json!({"credential_id": private_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    assert_eq!(edited["sources"][0]["credential_id"], private_id);
    assert_eq!(
        second_seen.lock().unwrap().last().map(String::as_str),
        Some("Token private-token")
    );
    assert!(!edited.to_string().contains("private-token"));
    assert!(!edited.to_string().contains("secret_blob"));

    let (status, stored, _) = call(
        &app,
        "GET",
        &format!("/api/credentials/{shared_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stored}");
    assert_eq!(stored["fields"]["url"], first);
    assert!(!stored.to_string().contains("shared-token"));

    let (status, denied, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}"),
        Some(&operator_cookie),
        Some(&team),
        Some(json!({"validate_certs": false})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(denied["error"], "you_are_not_allowed_to_do_this");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn netbox_sources_share_a_normal_credential() {
    let harness = TestApp::boot("netbox-shared", Options::default());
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

    let (addr, seen) = netbox_mock_recording().await;
    let (status, credential, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "NetBox Prod",
            "kind": "netbox",
            "secret": {"token": "secret-token", "url": addr}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{credential}");
    let credential_id = credential["id"].as_str().unwrap().to_string();

    let (status, first, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "NetBox shared",
            "sources": [{
                "kind": "netbox",
                "credential_id": credential_id,
                "query_filters": ["status=active"],
                "virtual_machines": false
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    assert_eq!(first["sources"][0]["credential_id"], credential_id);
    let first_id = first["id"].as_str().unwrap().to_string();
    let first_source = first["sources"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(
        seen.lock().unwrap().last().map(String::as_str),
        Some("Token secret-token")
    );

    let (status, second, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "NetBox second",
            "sources": [{
                "kind": "netbox",
                "credential_id": credential_id,
                "api_endpoint": addr,
                "query_filters": ["status=active"],
                "virtual_machines": false
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let second_id = second["id"].as_str().unwrap().to_string();
    assert_eq!(
        seen.lock().unwrap().last().map(String::as_str),
        Some("Token secret-token")
    );

    let (status, rotated, _) = call(
        &app,
        "PUT",
        &format!("/api/credentials/{credential_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "NetBox Prod", "secret": {"token": "rotated-token"}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    assert!(!rotated.to_string().contains("rotated-token"));
    for id in [&first_id, &second_id] {
        let (status, synced, _) = call(
            &app,
            "POST",
            &format!("/api/inventories/{id}/sync"),
            Some(&cookie),
            Some(&team),
            Some(json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{synced}");
        assert!(synced["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "web-1"));
        assert_eq!(
            seen.lock().unwrap().last().map(String::as_str),
            Some("Token rotated-token")
        );
    }

    let (status, ssh, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Not NetBox",
            "kind": "ssh",
            "secret": {"username": "deploy", "password": "ssh-pass"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{ssh}");
    let ssh_id = ssh["id"].as_str().unwrap();
    let (status, wrong_kind, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Wrong kind",
            "sources": [{
                "kind": "netbox",
                "credential_id": ssh_id,
                "api_endpoint": addr
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong_kind}");
    assert_eq!(wrong_kind["error"], "netbox_credential_has_the_wrong_kind");

    let (status, other_team, _) = call(
        &app,
        "POST",
        "/api/teams",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Other NetBox team"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other_team}");
    let other = other_team["id"].as_str().unwrap();
    let (status, foreign, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(other),
        Some(json!({
            "name": "Foreign NetBox",
            "kind": "netbox",
            "secret": {"token": "secret-token", "url": addr}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{foreign}");
    let foreign_id = foreign["id"].as_str().unwrap();
    let (status, wrong_team, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Wrong team",
            "sources": [{
                "kind": "netbox",
                "credential_id": foreign_id,
                "api_endpoint": addr
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{wrong_team}");
    assert_eq!(wrong_team["error"], "not_found");

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let row = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == credential_id)
        .expect("shared credential");
    assert_eq!(row["usages"].as_array().unwrap().len(), 2, "{row}");
    assert!(row["usages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|usage| usage["inventory_name"] == "NetBox shared"));

    let (status, refused, _) = call(
        &app,
        "DELETE",
        &format!("/api/credentials/{credential_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "credential_is_in_use");
    let names = refused["vars"]["names"].as_str().unwrap_or("");
    assert!(names.contains("NetBox shared / netbox"), "{names}");
    assert!(names.contains("NetBox second / netbox"), "{names}");

    let (status, synced, _) = call(
        &app,
        "POST",
        &format!("/api/inventories/{first_id}/sources/{first_source}/sync"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{synced}");
    assert_eq!(
        seen.lock().unwrap().last().map(String::as_str),
        Some("Token rotated-token")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn netbox_test_connection_reports_the_version_or_a_mapped_error() {
    let harness = TestApp::boot("netbox-test", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mock = axum::Router::new().route("/api/status/", axum::routing::get(nb_status));
    tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });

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

    let good = create_credential(
        &app,
        &cookie,
        &team,
        "Test NetBox",
        "netbox",
        json!({"token": "secret-token", "url": format!("http://{addr}")}),
    )
    .await;
    let (status, ok, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox/test",
        Some(&cookie),
        Some(&team),
        Some(json!({"credential_id": good})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ok}");
    assert_eq!(ok["version"], "4.2.1", "{ok}");

    let denied = create_credential(
        &app,
        &cookie,
        &team,
        "Wrong NetBox token",
        "netbox",
        json!({"token": "wrong-token", "url": format!("http://{addr}")}),
    )
    .await;
    let (status, denied, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox/test",
        Some(&cookie),
        Some(&team),
        Some(json!({"credential_id": denied})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{denied}");
    assert_eq!(denied["error"], "netbox.token_rejected", "{denied}");
    assert_eq!(denied["vars"]["status"], "403", "{denied}");

    let missing = create_credential(
        &app,
        &cookie,
        &team,
        "Wrong NetBox path",
        "netbox",
        json!({"token": "secret-token", "url": format!("http://{addr}/wrong")}),
    )
    .await;
    let (status, missing, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox/test",
        Some(&cookie),
        Some(&team),
        Some(json!({"credential_id": missing})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{missing}");
    assert_eq!(missing["error"], "netbox.address_not_found", "{missing}");
    assert_eq!(missing["vars"]["status"], "404", "{missing}");

    let unreachable = create_credential(
        &app,
        &cookie,
        &team,
        "Unreachable NetBox",
        "netbox",
        json!({"token": "secret-token", "url": "http://127.0.0.1:9"}),
    )
    .await;
    let (status, unreachable, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox/test",
        Some(&cookie),
        Some(&team),
        Some(json!({"credential_id": unreachable})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{unreachable}");
    assert_eq!(
        unreachable["error"], "netbox_is_not_reachable",
        "{unreachable}"
    );
    assert_eq!(
        unreachable["vars"]["host"], "http://127.0.0.1:9",
        "{unreachable}"
    );
    assert!(
        !unreachable.to_string().contains("error sending request"),
        "{unreachable}"
    );

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        None,
        Some(json!({
            "username": "watcher",
            "password": "watcher-pass",
            "display_name": "Watcher"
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
        Some(json!({"username": "watcher", "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, viewer_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "watcher", "password": "watcher-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let viewer_cookie = viewer_cookie.expect("viewer cookie");
    let (status, forbidden, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox/test",
        Some(&viewer_cookie),
        Some(&team),
        Some(json!({"credential_id": good})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{forbidden}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_an_inventory_keeps_its_shortcut_netbox_credential() {
    let harness = TestApp::boot("netbox-cred", Options::default());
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

    let (status, manual, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Unrelated NetBox Token",
            "kind": "netbox",
            "secret": {"token": "keep-me", "url": "http://127.0.0.1:9"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{manual}");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mock = axum::Router::new().route("/api/dcim/devices/", axum::routing::get(nb_devices));
    tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });

    let (status, prod, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Prod NB Token",
            "kind": "netbox",
            "secret": {"token": "secret-token", "url": format!("http://{addr}")}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{prod}");
    let prod_id = prod["id"].as_str().unwrap().to_string();

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories/netbox",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Prod NB",
            "credential_id": prod_id,
            "query_filters": ["status=active"],
            "virtual_machines": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let netbox_id = created["id"].as_str().unwrap();

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let names = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"Prod NB Token"), "{names:?}");
    assert!(names.contains(&"Unrelated NetBox Token"), "{names:?}");

    let (status, deleted, _) = call(
        &app,
        "DELETE",
        &format!("/api/inventories/{netbox_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{deleted}");

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let names = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"Prod NB Token"), "{names:?}");
    assert!(names.contains(&"Unrelated NetBox Token"), "{names:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_used_inventory_is_refused_with_the_template_names() {
    let harness = TestApp::boot("inv-in-use", Options::default());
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

    let (status, inventory, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Prod", "body": "[web]\nweb-1\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{inventory}");
    let inventory_id = inventory["id"].as_str().unwrap();

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Ping",
            "tool": "ansible",
            "entrypoint": "ping.yml",
            "inventory_id": inventory_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap();

    let (status, refused, _) = call(
        &app,
        "DELETE",
        &format!("/api/inventories/{inventory_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "inventory_is_in_use");
    assert!(
        refused["vars"]["names"].as_str().unwrap().contains("Ping"),
        "{refused}"
    );

    let (status, still_there, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{inventory_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{still_there}");

    let (status, detached, _) = call(
        &app,
        "PUT",
        &format!("/api/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Ping",
            "tool": "ansible",
            "entrypoint": "ping.yml",
            "inventory_id": ""
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detached}");

    let (status, deleted, _) = call(
        &app,
        "DELETE",
        &format!("/api/inventories/{inventory_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{deleted}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_an_inventory_keeps_shortcut_credentials_from_sources() {
    let harness = TestApp::boot("src-cred", Options::default());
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

    let (status, manual, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Unrelated NetBox Token",
            "kind": "netbox",
            "secret": {"token": "keep-me", "url": "http://127.0.0.1:9"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{manual}");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mock = axum::Router::new().route("/api/dcim/devices/", axum::routing::get(nb_devices));
    tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });

    let (status, prod, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Prod NB Token",
            "kind": "netbox",
            "secret": {"token": "secret-token", "url": format!("http://{addr}")}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{prod}");
    let prod_id = prod["id"].as_str().unwrap().to_string();

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Prod NB",
            "sources": [{
                "kind": "netbox",
                "name": "Prod NB",
                "credential_id": prod_id,
                "query_filters": ["status=active"],
                "virtual_machines": false
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let netbox_id = created["id"].as_str().unwrap();

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let names = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"Prod NB Token"), "{names:?}");
    assert!(names.contains(&"Unrelated NetBox Token"), "{names:?}");

    let (status, deleted, _) = call(
        &app,
        "DELETE",
        &format!("/api/inventories/{netbox_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{deleted}");

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let names = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"Prod NB Token"), "{names:?}");
    assert!(names.contains(&"Unrelated NetBox Token"), "{names:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_an_inventory_leaves_every_credential_row_untouched() {
    let harness = TestApp::boot("inv-cred-rows", Options::default());
    let (cookie, team) = harness.sign_in().await;

    let (status, credential) = harness
        .call(
            "POST",
            "/api/credentials",
            Some(&cookie),
            Some(&team),
            Some(json!({
                "name": "Source Token",
                "kind": "github",
                "secret": {"token": "keep-me"}
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{credential}");
    let credential_id = credential["id"].as_str().unwrap().to_string();

    let (status, inventory) = harness
        .call(
            "POST",
            "/api/inventories",
            Some(&cookie),
            Some(&team),
            Some(json!({"name": "Sourced", "body": "[web]\nweb-1\n"})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{inventory}");
    let inventory_id = inventory["id"].as_str().unwrap().to_string();

    harness
        .execute_sql(&format!(
            "INSERT INTO inventory_sources (id, inventory_id, name, kind, source_json, \
             credential_id, body, position, created_at) VALUES ('source-{inventory_id}', \
             '{inventory_id}', 'source', 'ini', '{{}}', '{credential_id}', '', 1, \
             '2024-01-01T00:00:00Z')"
        ))
        .await;

    let snapshot = format!(
        "SELECT id || '|' || name || '|' || kind || '|' || created_at || '|' || auto || '|' \
         || disabled FROM credentials WHERE id = '{credential_id}'"
    );
    let before = harness.sql_text(&snapshot).await;
    assert_eq!(before.len(), 1, "{before:?}");
    let rows = harness.sql_i64("SELECT COUNT(*) FROM credentials").await;

    let (status, deleted) = harness
        .call(
            "DELETE",
            &format!("/api/inventories/{inventory_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{deleted}");

    let after = harness.sql_text(&snapshot).await;
    assert_eq!(before, after);
    assert_eq!(
        harness.sql_i64("SELECT COUNT(*) FROM credentials").await,
        rows
    );
    assert_eq!(
        harness
            .sql_i64(&format!(
                "SELECT COUNT(*) FROM inventory_sources WHERE inventory_id = '{inventory_id}'"
            ))
            .await,
        0
    );
    assert_eq!(
        harness
            .sql_i64(&format!(
                "SELECT COUNT(*) FROM inventories WHERE id = '{inventory_id}'"
            ))
            .await,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_ini_inventory_is_rejected_with_the_line_number() {
    let harness = TestApp::boot("bad-ini", Options::default());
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

    let (status, broken, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Broken INI", "body": "[all\nh1 ansible_host=\n[[["})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{broken}");
    assert_eq!(broken["error"], "inventory_ini_is_invalid");
    assert_eq!(broken["vars"]["line"], "1");

    let (status, valid, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Good INI", "body": "[web]\nweb-1 ansible_host=10.0.0.5\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{valid}");
    let valid_id = valid["id"].as_str().unwrap();

    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{valid_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Good INI", "body": "[web]\n[db\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{updated}");
    assert_eq!(updated["error"], "inventory_ini_is_invalid");
    assert_eq!(updated["vars"]["line"], "2");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn broken_ini_bodies_are_rejected_on_the_source_endpoints() {
    let harness = TestApp::boot("bad-ini-sources", Options::default());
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

    let broken = "[all\nh1 ansible_host=\n[[[";

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Broken sources", "sources": [{"kind": "ini", "body": broken}]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{created}");
    assert_eq!(created["error"], "inventory_ini_is_invalid");
    assert_eq!(created["vars"]["line"], "1");

    let (status, good, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Good sources", "sources": [{"kind": "ini", "body": "[web]\nweb-1 ansible_host=10.0.0.5\n"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{good}");
    let inventory_id = good["id"].as_str().unwrap();
    let source_id = good["sources"][0]["id"].as_str().unwrap();

    let (status, added, _) = call(
        &app,
        "POST",
        &format!("/api/inventories/{inventory_id}/sources"),
        Some(&cookie),
        Some(&team),
        Some(json!({"kind": "ini", "body": broken})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{added}");
    assert_eq!(added["error"], "inventory_ini_is_invalid");
    assert_eq!(added["vars"]["line"], "1");

    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"body": broken})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{updated}");
    assert_eq!(updated["error"], "inventory_ini_is_invalid");
    assert_eq!(updated["vars"]["line"], "1");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn broken_yaml_inventories_are_rejected_with_the_line_number() {
    let harness = TestApp::boot("bad-yaml", Options::default());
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

    let broken = "all: [hosts";
    let valid = "all:\n  hosts:\n    web-1:\n      ansible_host: 10.0.0.8\n";

    let (status, rejected, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Broken YAML", "body": broken})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "inventory_yaml_is_invalid");
    assert_eq!(rejected["vars"]["line"], "1");

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Broken YAML source", "sources": [{"kind": "ini", "body": broken}]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{created}");
    assert_eq!(created["error"], "inventory_yaml_is_invalid");
    assert_eq!(created["vars"]["line"], "1");

    let (status, good, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Good YAML", "sources": [{"kind": "ini", "body": valid}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{good}");
    let inventory_id = good["id"].as_str().unwrap();
    let source_id = good["sources"][0]["id"].as_str().unwrap();

    let (status, added, _) = call(
        &app,
        "POST",
        &format!("/api/inventories/{inventory_id}/sources"),
        Some(&cookie),
        Some(&team),
        Some(json!({"kind": "ini", "body": broken})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{added}");
    assert_eq!(added["error"], "inventory_yaml_is_invalid");
    assert_eq!(added["vars"]["line"], "1");

    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"body": broken})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{updated}");
    assert_eq!(updated["error"], "inventory_yaml_is_invalid");
    assert_eq!(updated["vars"]["line"], "1");

    let (status, kept, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{inventory_id}/sources/{source_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["body"], valid);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_an_inventory_keeps_shortcut_credentials_referenced_in_workflows() {
    let harness = TestApp::boot_sqlite("cred-guard", Options::default());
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
    let cookie = cookie.expect("session cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let (status, manual, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Unrelated NetBox Token",
            "kind": "netbox",
            "secret": {"token": "keep-me", "url": "http://127.0.0.1:9"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{manual}");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mock = axum::Router::new().route("/api/dcim/devices/", axum::routing::get(nb_devices));
    tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });

    let (status, prod, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Prod NB Token",
            "kind": "netbox",
            "secret": {"token": "secret-token", "url": format!("http://{addr}")}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{prod}");
    let prod_id = prod["id"].as_str().unwrap().to_string();

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Prod NB",
            "sources": [{
                "kind": "netbox",
                "name": "Prod NB",
                "credential_id": prod_id.clone(),
                "query_filters": ["status=active"],
                "virtual_machines": false
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let netbox_id = created["id"].as_str().unwrap();
    {
        let db = state.db().unwrap();
        db.execute("UPDATE credentials SET auto = 1 WHERE id = ?1", [&prod_id])
            .unwrap();
    }

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let auto_credential = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "Prod NB Token")
        .expect("auto credential")["id"]
        .as_str()
        .unwrap()
        .to_string();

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
    let demo = projects
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "Demo")
        .expect("Demo project")["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, plain, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Testsysteme", "body": "test-1 ansible_connection=local\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{plain}");
    let plain_id = plain["id"].as_str().unwrap().to_string();

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "patch-server",
            "tool": "ansible",
            "project_id": demo,
            "inventory_id": plain_id,
            "entrypoint": "site.yml",
            "spec": {"job_type": "run", "limit": "test", "forks": 5}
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
            "name": "Guard",
            "graph": {
                "nodes": [{
                    "id": "test",
                    "template_id": template_id,
                    "name": "test",
                    "x": 40,
                    "y": 40,
                    "convergence": "any",
                    "overrides": {"credential_id": auto_credential}
                }],
                "edges": []
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");

    let (status, deleted, _) = call(
        &app,
        "DELETE",
        &format!("/api/inventories/{netbox_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{deleted}");

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let names = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"Prod NB Token"), "{names:?}");
    assert!(names.contains(&"Unrelated NetBox Token"), "{names:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn inventory_sources_and_ansible_check_options() {
    let harness = TestApp::boot("mix", Options::default());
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
    let demo = projects
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "Demo")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Gemischt",
            "sources": [
                {"kind": "ini", "name": "Extra", "body": "[web]\nweb-1 ansible_host=10.0.0.8\n"},
                {"kind": "project", "project_id": demo, "path": "inventory/hosts.ini"}
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["source_kind"], "mixed");
    assert_eq!(created["source_count"], 2);
    let names: Vec<&str> = created["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|host| host["name"].as_str())
        .collect();
    assert!(names.contains(&"web-1"), "{created}");
    assert!(names.contains(&"localhost"), "{created}");
    let inventory_id = created["id"].as_str().unwrap();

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
        "Mixed NetBox",
        "netbox",
        json!({"token": "secret-token", "url": format!("http://{addr}")}),
    )
    .await;
    let (status, with_netbox, _) = call(
        &app,
        "POST",
        &format!("/api/inventories/{inventory_id}/sources"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "kind": "netbox",
            "name": "DC",
            "credential_id": netbox_credential,
            "group_by": ["sites"],
            "query_filters": ["status=active"],
            "virtual_machines": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{with_netbox}");
    assert_eq!(with_netbox["source_count"], 3);
    assert!(with_netbox["body"].as_str().unwrap_or("").contains("web-1"));
    assert!(!with_netbox["body"]
        .as_str()
        .unwrap_or("")
        .contains("secret-token"));
    let ini_source = with_netbox["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|source| source["kind"] == "ini")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, dropped, _) = call(
        &app,
        "DELETE",
        &format!("/api/inventories/{inventory_id}/sources/{ini_source}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{dropped}");
    assert_eq!(dropped["source_count"], 2);
    assert!(dropped["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|host| host["name"] == "localhost"));

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Dry-Run",
            "tool": "ansible",
            "project_id": demo,
            "inventory_id": inventory_id,
            "entrypoint": "site.yml",
            "spec": {
                "job_type": "check",
                "tags": "ping",
                "skip_tags": "slow",
                "limit": "web:&db",
                "diff": true,
                "verbosity": 2,
                "forks": 5
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    assert_eq!(template["spec"]["job_type"], "check");
    assert_eq!(template["spec"]["tags"], "ping");
    assert_eq!(template["spec"]["limit"], "web:&db");
    let (status, rejected, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Kaputte Tags",
            "tool": "ansible",
            "project_id": demo,
            "entrypoint": "site.yml",
            "spec": {"tags": "-evil"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn inventory_import_loads_adjacent_group_and_host_vars() {
    let project_root = temp_dir("inventory-vars-project");
    let inventory = project_root.join("inventory");
    std::fs::create_dir_all(inventory.join("group_vars/all")).unwrap();
    std::fs::create_dir_all(inventory.join("host_vars")).unwrap();
    std::fs::write(
        inventory.join("hosts.yml"),
        "\
all:
  children:
    web:
      hosts:
        web-1:
          inline_var: from-inline
",
    )
    .unwrap();
    std::fs::write(
        inventory.join("group_vars/all/00-base.yml"),
        "level: all\naccounts_users:\n  - ada\nchanged_in_all: before\n",
    )
    .unwrap();
    std::fs::write(
        inventory.join("group_vars/all/vault.yml"),
        "$ANSIBLE_VAULT;1.1;AES256\n633638343936333336353534\n",
    )
    .unwrap();
    std::fs::write(
        inventory.join("host_vars/web-1.yml"),
        "level: host\nhost_only: yes\n",
    )
    .unwrap();

    let mut options = Options::default();
    options.project_roots.push(project_root.clone());
    let harness = TestApp::boot("inventory-vars-api", options);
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

    let (status, project, _) = call(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Inventory vars",
            "source_type": "path",
            "source": project_root.display().to_string()
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().unwrap();

    let (status, imported, _) = call(
        &app,
        "POST",
        "/api/v1/inventories/import",
        Some(&cookie),
        Some(&team),
        Some(json!({"project_id": project_id, "path": "inventory/hosts.yml"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{imported}");
    let inventory_id = imported["id"].as_str().unwrap();

    let (status, host, _) = call(
        &app,
        "GET",
        &format!("/api/v1/inventories/{inventory_id}/hosts/web-1"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{host}");
    let vars = host["vars"].as_array().unwrap();
    let find = |name: &str| vars.iter().find(|item| item["name"] == name);
    assert_eq!(find("level").unwrap()["value"], "host");
    assert_eq!(find("inline_var").unwrap()["value"], "from-inline");
    assert_eq!(find("host_only").unwrap()["value"], "yes");
    assert!(find("accounts_users").unwrap()["value"]
        .as_str()
        .unwrap()
        .contains("ada"));
    let vault = vars
        .iter()
        .find(|item| item["name"] == "group_vars/all/vault.yml")
        .expect("masked vault placeholder");
    assert_eq!(vault["masked"], true);
    assert_eq!(vault["value"], "••••••");
    assert!(!vault.to_string().contains("ANSIBLE_VAULT"));

    let (status, group, _) = call(
        &app,
        "GET",
        &format!("/api/v1/inventories/{inventory_id}/groups/all"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{group}");
    let group_vars = group["effective_vars"].as_array().unwrap();
    assert!(group_vars
        .iter()
        .any(|item| item["name"] == "changed_in_all" && item["value"] == "before"));
    assert!(group_vars
        .iter()
        .any(|item| item["name"] == "group_vars/all/vault.yml" && item["masked"] == true));

    std::fs::write(
        inventory.join("group_vars/all/00-base.yml"),
        "level: all\naccounts_users:\n  - ada\nchanged_in_all: after\n",
    )
    .unwrap();
    let (status, synced, _) = call(
        &app,
        "POST",
        &format!("/api/v1/inventories/{inventory_id}/sync"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{synced}");
    let (status, host, _) = call(
        &app,
        "GET",
        &format!("/api/v1/inventories/{inventory_id}/hosts/web-1"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{host}");
    assert!(host["vars"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["name"] == "changed_in_all" && item["value"] == "after"));

    let _ = std::fs::remove_dir_all(project_root);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn inventory_syncs_roll_up_the_operator_and_the_result() {
    let harness = TestApp::boot("inventory-sync-rollup", Options::default());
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
    let cookie = cookie.expect("admin session cookie");
    let team = me["teams"][0]["id"].as_str().unwrap().to_string();

    let examples = format!("{}/examples/demo", env!("CARGO_MANIFEST_DIR"));
    let (status, project, _) = call(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Inventory source", "source_type": "path", "source": examples})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().unwrap().to_string();

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/v1/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "sync-operator",
            "display_name": "Sync operator",
            "password": "operator-pass"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, _) = call(
        &app,
        "POST",
        &format!("/api/v1/teams/{team}/members"),
        Some(&cookie),
        Some(&team),
        Some(json!({"username": "sync-operator", "role": "operator"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, operator_me, operator_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "sync-operator", "password": "operator-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{operator_me}");
    let operator_cookie = operator_cookie.expect("operator session cookie");

    let (status, created, _) = call(
        &app,
        "POST",
        "/api/v1/inventories",
        Some(&operator_cookie),
        Some(&team),
        Some(json!({
            "name": "Synced inventory",
            "sources": [{
                "kind": "project",
                "project_id": project_id,
                "path": "inventory/hosts.ini"
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let inventory_id = created["id"].as_str().unwrap().to_string();
    let source_id = created["sources"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(created["last_sync_status"], "");
    assert_eq!(created["last_sync_by"], "");

    let (status, per_source, _) = call(
        &app,
        "POST",
        &format!("/api/v1/inventories/{inventory_id}/sources/{source_id}/sync"),
        Some(&operator_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{per_source}");
    assert_eq!(per_source["last_sync_status"], "success");
    assert_eq!(per_source["last_sync_by"], "sync-operator");
    assert!(!per_source["last_sync_at"].as_str().unwrap().is_empty());

    let (status, whole, _) = call(
        &app,
        "POST",
        &format!("/api/v1/inventories/{inventory_id}/sync"),
        Some(&operator_cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{whole}");
    assert_eq!(whole["last_sync_status"], "success");
    assert_eq!(whole["last_sync_by"], "sync-operator");
    let successful_at = whole["last_sync_at"].clone();

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/v1/inventories",
        Some(&operator_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let summary = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == inventory_id)
        .unwrap();
    assert_eq!(summary["last_sync_status"], "success");
    assert_eq!(summary["last_sync_by"], "sync-operator");
    assert_eq!(summary["last_sync_at"], successful_at);

    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{project_id}"),
        Some(&operator_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, failed, _) = call(
        &app,
        "POST",
        &format!("/api/v1/inventories/{inventory_id}/sync"),
        Some(&operator_cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_ne!(status, StatusCode::OK, "{failed}");
    let (status, after, _) = call(
        &app,
        "GET",
        &format!("/api/v1/inventories/{inventory_id}"),
        Some(&operator_cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert_eq!(after["last_sync_status"], "failed");
    assert_eq!(after["last_sync_by"], "sync-operator");
    assert_eq!(after["last_sync_at"], successful_at);

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/v1/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "sync-viewer",
            "display_name": "Sync viewer",
            "password": "viewer-pass"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, _) = call(
        &app,
        "POST",
        &format!("/api/v1/teams/{team}/members"),
        Some(&cookie),
        Some(&team),
        Some(json!({"username": "sync-viewer", "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, viewer_me, viewer_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "sync-viewer", "password": "viewer-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer_me}");
    let viewer_cookie = viewer_cookie.expect("viewer session cookie");
    let (status, denied, _) = call(
        &app,
        "POST",
        &format!("/api/v1/inventories/{inventory_id}/sync"),
        Some(&viewer_cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_static_inventory_over_the_size_limit_is_rejected() {
    let harness = TestApp::boot("inventory-limit", Options::default());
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

    let too_many_hosts = format!(
        "[all]\n{}",
        (1..=10_001)
            .map(|index| format!("host-{index}\n"))
            .collect::<String>()
    );
    let (status, rejected, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Too many hosts", "body": too_many_hosts})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "inventory_has_too_many_hosts");
    assert_eq!(rejected["vars"]["max"], "10000");

    let too_large = format!("[all]\n{}", "h".repeat(1_000_000));
    let (status, rejected, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Too large", "body": too_large})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "inventory_body_is_too_large");
    assert_eq!(rejected["vars"]["max_bytes"], "1000000");

    let too_many_groups = (1..=55_618)
        .map(|index| format!("[g{index}:vars]\na=1\n"))
        .collect::<String>();
    let group_started = Instant::now();
    let (status, rejected, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Too many groups", "body": too_many_groups})),
    )
    .await;
    let group_elapsed = group_started.elapsed();
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "inventory_has_too_many_groups");
    assert_eq!(rejected["vars"]["max"], "10000");
    assert!(
        group_elapsed < Duration::from_secs(5),
        "group rejection took {group_elapsed:?}"
    );

    let body = format!(
        "[web]\n{}",
        (1..=3_000)
            .map(|index| format!(
                "web-{index} ansible_host=10.0.{}.{}\n",
                index / 256,
                index % 256
            ))
            .collect::<String>()
    );
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Bounded hosts", "body": body})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["host_count"], 3_000);
    let id = created["id"].as_str().unwrap().to_string();

    let started = Instant::now();
    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    let elapsed = started.elapsed();
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert!(elapsed < Duration::from_secs(5), "list took {elapsed:?}");
    let rows = listed.as_array().unwrap();
    assert!(rows.iter().all(|item| item["name"] != "Too many hosts"
        && item["name"] != "Too many groups"
        && item["name"] != "Too large"));
    let summary = rows.iter().find(|item| item["id"] == id).unwrap();
    assert_eq!(summary["host_count"], 3_000);
    assert_eq!(summary["group_count"], 1);

    let at_limit = format!(
        "[all]\n{}",
        (1..=10_000)
            .map(|index| format!("host-{index}\n"))
            .collect::<String>()
    );
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "At the host limit", "body": at_limit})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["host_count"], 10_000);

    let over_update = format!(
        "[all]\n{}",
        (1..=10_001)
            .map(|index| format!("host-{index}\n"))
            .collect::<String>()
    );
    let (status, rejected, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Bounded hosts", "body": over_update})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "inventory_has_too_many_hosts");

    let (status, detail, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["host_count"], 3_000);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_an_inventory_removes_only_its_fact_cache() {
    let harness = TestApp::boot("fact-cache-delete", Options::default());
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

    let mut ids = Vec::new();
    for name in ["First cache", "Second cache"] {
        let (status, created, _) = call(
            &app,
            "POST",
            "/api/inventories",
            Some(&cookie),
            Some(&team),
            Some(json!({"name": name, "body": "[web]\nweb-01\n"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        ids.push(created["id"].as_str().unwrap().to_string());
    }

    let first = dir.join("cache").join(&team).join("facts").join(&ids[0]);
    let second = dir.join("cache").join(&team).join("facts").join(&ids[1]);
    let other_team = dir
        .join("cache")
        .join("another-team")
        .join("facts")
        .join(&ids[0]);
    for path in [&first, &second, &other_team] {
        std::fs::create_dir_all(path).unwrap();
        std::fs::write(path.join("server"), "facts").unwrap();
    }

    let (status, deleted, _) = call(
        &app,
        "DELETE",
        &format!("/api/inventories/{}", ids[0]),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{deleted}");
    assert!(!first.exists());
    assert!(second.join("server").is_file());
    assert!(other_team.join("server").is_file());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn constructed_inventory_computes_hosts_groups_and_variables() {
    let harness = TestApp::boot("constructed", Options::default());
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

    let first = "[web]\n\
web-1 role=web env=prod\n\
web-2 role=web env=dev\n\
[db]\n\
db-1 role=db env=prod\n";
    let second = "[web]\n\
web-1 role=web env=prod owner=later\n\
web-3 role=web env=prod\n";
    let mut ids = Vec::new();
    for (name, body) in [("First", first), ("Second", second)] {
        let (status, created, _) = call(
            &app,
            "POST",
            "/api/inventories",
            Some(&cookie),
            Some(&team),
            Some(json!({"name": name, "body": body})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        ids.push(created["id"].as_str().unwrap().to_string());
    }

    let body = "plugin: ansible.builtin.constructed\n\
strict: false\n\
source_vars:\n  region: eu\n\
limit: web\n\
compose:\n  label: role ~ \"-\" ~ env\n  upper: role | upper\n\
groups:\n  production: env == \"prod\"\n  only_web: role == \"web\"\n\
keyed_groups:\n  - key: role\n    prefix: role\n";
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Constructed",
            "kind": "constructed",
            "input_ids": ids.clone(),
            "body": body,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["host_count"], 3);
    assert_eq!(created["source_kind"], "constructed");
    assert_eq!(created["input_ids"], json!(ids));
    let (status, detail, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert!(
        detail["body"].as_str().unwrap_or("").contains("groups:"),
        "{detail}"
    );

    let (status, hosts, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/hosts"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hosts}");
    assert_eq!(hosts["total"], 3);
    let names: Vec<&str> = hosts["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|host| host["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["web-1", "web-2", "web-3"]);

    let (status, host, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/hosts/web-1"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{host}");
    let vars: std::collections::BTreeMap<&str, &str> = host["vars"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["name"].as_str().unwrap(),
                item["value"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(vars.get("owner"), Some(&"later"));
    assert_eq!(vars.get("label"), Some(&"web-prod"));
    assert_eq!(vars.get("upper"), Some(&"WEB"));
    assert_eq!(vars.get("region"), Some(&"eu"));
    let groups: Vec<&str> = host["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect();
    assert!(groups.contains(&"production"), "{groups:?}");
    assert!(groups.contains(&"only_web"), "{groups:?}");
    assert!(groups.contains(&"role_web"), "{groups:?}");

    let (status, groups, _) = call(
        &app,
        "GET",
        &format!("/api/inventories/{id}/groups"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{groups}");
    let group = groups["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["name"] == "production")
        .unwrap();
    assert_eq!(group["host_count"], 2);

    let (status, refused, _) = call(
        &app,
        "DELETE",
        &format!("/api/inventories/{}", ids[0]),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "inventory_is_in_use");
    assert!(refused["vars"]["names"]
        .as_str()
        .unwrap()
        .contains("Constructed"));

    let (status, refused, _) = call(
        &app,
        "POST",
        &format!("/api/inventories/{id}/sync"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "constructed_inventory_cannot_be_synced");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn constructed_preview_reports_counts_warnings_and_masks_values() {
    let harness = TestApp::boot("constructed-preview", Options::default());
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

    let (status, input, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Preview input",
            "body": "[web]\nweb-1 os_family=Debian db_password=hunter2\n[prod]\nweb-1\n[db]\ndb-1 os_family=Debian\n",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{input}");
    let input_id = input["id"].as_str().unwrap().to_string();

    let body = "plugin: ansible.builtin.constructed\n\
limit: web:&prod:ghost\n\
compose:\n  missing: missing_var\n\
groups:\n  empty_group: inventory_hostname == \"ghost\"\n  known: inventory_hostname == \"web-1\"\n\
keyed_groups:\n  - key: os_family\n    prefix: os\n";
    let (status, preview, _) = call(
        &app,
        "POST",
        "/api/inventories/constructed/preview",
        Some(&cookie),
        Some(&team),
        Some(json!({"input_ids": [input_id.clone()], "body": body})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["host_count"], 1);
    assert_eq!(preview["hosts"], json!(["web-1"]));
    assert!(preview["group_count"].as_u64().unwrap() >= 4, "{preview}");
    let groups: Vec<&str> = preview["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|group| group["name"].as_str().unwrap())
        .collect();
    for name in ["web", "prod", "empty_group", "known", "os_debian"] {
        assert!(groups.contains(&name), "{name} missing from {groups:?}");
    }
    let warnings: Vec<&str> = preview["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|warning| warning["key"].as_str().unwrap())
        .collect();
    assert!(
        warnings.contains(&"constructed_preview_empty_group"),
        "{warnings:?}"
    );
    assert!(
        warnings.contains(&"constructed_preview_limit_matches_nothing"),
        "{warnings:?}"
    );
    assert!(
        warnings.contains(&"constructed_preview_unknown_variable"),
        "{warnings:?}"
    );
    let variables: Vec<&str> = preview["variables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    assert!(variables.contains(&"os_family"), "{variables:?}");
    let sample = &preview["sample_host"];
    assert_eq!(sample["name"], "web-1");
    let masked = sample["vars"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "db_password")
        .expect("db_password");
    assert_eq!(masked["value"], "••••••");
    assert_eq!(masked["masked"], true);
    assert!(!preview.to_string().contains("hunter2"), "{preview}");

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        None,
        Some(json!({
            "username": "preview-viewer",
            "password": "viewer-pass",
            "display_name": "Preview viewer"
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
        Some(json!({"username": "preview-viewer", "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, viewer_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "preview-viewer", "password": "viewer-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let viewer_cookie = viewer_cookie.expect("viewer cookie");
    let (status, allowed, _) = call(
        &app,
        "POST",
        "/api/inventories/constructed/preview",
        Some(&viewer_cookie),
        Some(&team),
        Some(json!({"input_ids": [input_id.clone()], "body": body})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{allowed}");

    let (status, other_team, _) = call(
        &app,
        "POST",
        "/api/teams",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Preview other team"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other_team}");
    let other_team_id = other_team["id"].as_str().unwrap().to_string();
    let (status, foreign, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&other_team_id),
        Some(json!({"name": "Foreign input", "body": "[web]\nweb-9\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{foreign}");
    let foreign_id = foreign["id"].as_str().unwrap().to_string();
    let (status, refused, _) = call(
        &app,
        "POST",
        "/api/inventories/constructed/preview",
        Some(&cookie),
        Some(&team),
        Some(json!({"input_ids": [foreign_id], "body": body})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "constructed_inventory_input_is_missing");

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        None,
        Some(json!({
            "username": "preview-outsider",
            "password": "outsider-pass",
            "display_name": "Preview outsider"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, outsider_cookie) = call(
        &app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "preview-outsider", "password": "outsider-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let outsider_cookie = outsider_cookie.expect("outsider cookie");
    let (status, refused, _) = call(
        &app,
        "POST",
        "/api/inventories/constructed/preview",
        Some(&outsider_cookie),
        Some(&team),
        Some(json!({"input_ids": [input_id], "body": body})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn constructed_inventory_rejects_bad_inputs_and_config() {
    let harness = TestApp::boot("constructed-reject", Options::default());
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

    let (status, input, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Input", "body": "[web]\nweb-1\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{input}");
    let input_id = input["id"].as_str().unwrap().to_string();

    let valid = "plugin: ansible.builtin.constructed\nlimit: web\n";
    let cases = [
        (
            "bad yaml",
            "plugin: [",
            "constructed_inventory_yaml_is_invalid",
        ),
        (
            "unknown key",
            "plugin: ansible.builtin.constructed\nextra: true\n",
            "constructed_inventory_key_is_unknown",
        ),
        (
            "other plugin",
            "plugin: other.inventory\n",
            "constructed_inventory_plugin_is_unknown",
        ),
    ];
    for (name, body, key) in cases {
        let (status, refused, _) = call(
            &app,
            "POST",
            "/api/inventories",
            Some(&cookie),
            Some(&team),
            Some(json!({
                "name": name,
                "kind": "constructed",
                "input_ids": [input_id],
                "body": body,
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(refused["error"], key, "{refused}");
    }

    let (status, other_team, _) = call(
        &app,
        "POST",
        "/api/teams",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Other team"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other_team}");
    let other_team_id = other_team["id"].as_str().unwrap().to_string();
    let (status, foreign, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&other_team_id),
        Some(json!({"name": "Foreign", "body": "[web]\nweb-9\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{foreign}");
    let foreign_id = foreign["id"].as_str().unwrap().to_string();
    let (status, refused, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Cross team",
            "kind": "constructed",
            "input_ids": [foreign_id],
            "body": valid,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "constructed_inventory_input_is_missing");

    let (status, constructed, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Constructed",
            "kind": "constructed",
            "input_ids": [input_id],
            "body": valid,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{constructed}");
    let constructed_id = constructed["id"].as_str().unwrap().to_string();

    let (status, refused, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{constructed_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Constructed",
            "input_ids": [constructed_id],
            "body": valid,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(
        refused["error"],
        "constructed_inventory_input_is_the_inventory_itself"
    );

    let (status, refused, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Nested",
            "kind": "constructed",
            "input_ids": [constructed_id],
            "body": valid,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(
        refused["error"],
        "constructed_inventory_input_is_constructed"
    );

    let too_many: Vec<String> = (0..9).map(|index| format!("missing-{index}")).collect();
    let (status, refused, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Too many",
            "kind": "constructed",
            "input_ids": too_many,
            "body": valid,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(
        refused["error"],
        "constructed_inventory_has_too_many_inputs"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn constructed_preview_keeps_health_responsive_under_load() {
    let harness = TestApp::boot("constructed-load", Options::default());
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;

    let body = (0..900)
        .map(|index| {
            format!(
                "host-{index:03} ansible_host=10.0.{}.{}\n",
                index / 200,
                index % 200
            )
        })
        .collect::<String>();
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Load input", "body": body})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let input_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["host_count"], 900);

    let mut tasks = Vec::new();
    for index in 0..8 {
        let app = app.clone();
        let cookie = cookie.clone();
        let team = team.clone();
        let input_id = input_id.clone();
        tasks.push(tokio::spawn(async move {
            let config =
                format!("plugin: ansible.builtin.constructed\ngroups:\n  group_{index}: 'true'\n");
            call(
                &app,
                "POST",
                "/api/inventories/constructed/preview",
                Some(&cookie),
                Some(&team),
                Some(json!({
                    "id": "",
                    "input_ids": [input_id],
                    "body": config,
                })),
            )
            .await
        }));
    }

    tokio::time::sleep(Duration::from_millis(20)).await;
    let started = Instant::now();
    let (status, _, bytes) = request(&app, "GET", "/healthz", &[], None).await;
    let elapsed = started.elapsed();
    assert_eq!(status, StatusCode::OK);
    assert!(bytes.starts_with(b"ok"), "{bytes:?}");
    assert!(
        elapsed < Duration::from_millis(100),
        "health took {elapsed:?} while previews run"
    );

    for task in tasks {
        let (status, preview, _) = task.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(preview["host_count"], 900, "{preview}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn constructed_save_and_list_succeed_with_a_large_input() {
    let harness = TestApp::boot("constructed-save-list", Options::default());
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;

    let body = (0..900)
        .map(|index| {
            format!(
                "host-{index:03} ansible_host=10.1.{}.{}\n",
                index / 200,
                index % 200
            )
        })
        .collect::<String>();
    let (status, input, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Save input", "body": body})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{input}");
    let input_id = input["id"].as_str().unwrap().to_string();

    let config = "plugin: ansible.builtin.constructed\ngroups:\n  all_hosts: 'true'\n";
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Large constructed",
            "kind": "constructed",
            "input_ids": [input_id],
            "body": config,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["host_count"], 900);

    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/inventories/{id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Large constructed",
            "input_ids": [input_id],
            "body": config,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["host_count"], 900);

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
    let summary = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap();
    assert_eq!(summary["host_count"], 900);
}
