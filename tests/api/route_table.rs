use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

pub const ROUTE_PREFIX: &str = "/api";

#[derive(Clone, Copy)]
pub enum Shape {
    Strict(fn() -> Value),
    AnyJson,
    Raw,
    None,
}

pub struct Route {
    pub method: &'static str,
    pub path: &'static str,
    pub shape: Shape,
}

pub fn empty() -> Value {
    json!({})
}

pub fn login_body() -> Value {
    json!({"username": "admin", "password": "test-admin-pass"})
}

pub fn me_body() -> Value {
    json!({"display_name": "Admin"})
}

pub fn token_body() -> Value {
    json!({"name": "proptest"})
}

pub fn user_body() -> Value {
    json!({"username": "prop-user", "password": "prop-user-pass", "display_name": "Prop"})
}

pub fn user_update_body() -> Value {
    json!({"display_name": "Prop", "is_admin": false, "disabled": false})
}

pub fn team_body() -> Value {
    json!({"name": "Prop team"})
}

pub fn member_body() -> Value {
    json!({"username": "prop-user", "role": "viewer"})
}

pub fn organization_body() -> Value {
    json!({"name": "Prop org"})
}

pub fn chat_body() -> Value {
    json!({"message": "hello"})
}

pub fn action_body() -> Value {
    json!({"id": "proptest"})
}

pub fn credential_body() -> Value {
    json!({"name": "prop-cred", "kind": "ssh", "secret": {}})
}

pub fn credential_update_body() -> Value {
    json!({"name": "prop-cred"})
}

pub fn import_body() -> Value {
    json!({"project_id": "proptest", "path": "hosts.ini"})
}

pub fn netbox_body() -> Value {
    json!({"name": "prop-netbox"})
}

pub fn constructed_preview_body() -> Value {
    json!({"input_ids": [], "body": ""})
}

pub fn source_body() -> Value {
    json!({"kind": "static"})
}

pub fn inventory_body() -> Value {
    json!({"name": "prop-inventory"})
}

pub fn inventory_update_body() -> Value {
    json!({"name": "prop-inventory"})
}

pub fn environment_body() -> Value {
    json!({"name": "prop-environment", "image": "alpine", "tool": "shell"})
}

pub fn settings_body() -> Value {
    json!({"ldap": {}, "proxy": {}, "runner": "local", "job_timeout_secs": 60})
}

pub fn database_target_body() -> Value {
    json!({"host": "db.test", "database": "koreograf", "user": "koreograf"})
}

pub fn database_start_body() -> Value {
    json!({"id": "proptest"})
}

pub fn project_body() -> Value {
    json!({"name": "prop-project", "source_type": "local", "source": "."})
}

pub fn project_update_body() -> Value {
    json!({"name": "prop-project"})
}

pub fn template_body() -> Value {
    json!({"name": "prop-template", "tool": "shell", "spec": {"script": "echo ok"}})
}

pub fn template_group_body() -> Value {
    json!({"name": "prop-group"})
}

pub fn template_group_save_body() -> Value {
    json!({"groups": []})
}

pub fn schedule_body() -> Value {
    json!({
        "name": "prop-schedule",
        "timezone": "Europe/Berlin",
        "start_date": "2026-01-05",
        "start_time": "10:00",
        "frequency": "daily"
    })
}

pub fn schedule_preview_body() -> Value {
    json!({
        "timezone": "Europe/Berlin",
        "start_date": "2026-01-05",
        "start_time": "10:00",
        "frequency": "daily"
    })
}

pub fn enabled_body() -> Value {
    json!({"enabled": true})
}

pub fn missed_body() -> Value {
    json!({"accept": true})
}

pub fn service_account_body() -> Value {
    json!({"username": "prop-service", "display_name": "Prop service"})
}

pub fn workflow_body() -> Value {
    json!({"name": "prop-workflow"})
}

pub fn hook_body() -> Value {
    json!({"name": "prop-hook", "match_alertname": "DiskSpaceLow"})
}

pub fn test_mail_body() -> Value {
    json!({"recipient": "prop@example.test"})
}

pub const ROUTES: &[Route] = &[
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
        path: "/inventories/constructed/preview",
        shape: Shape::Strict(constructed_preview_body),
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
        method: "POST",
        path: "/mail/test",
        shape: Shape::Strict(test_mail_body),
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
    Route {
        method: "DELETE",
        path: "/cache",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/cache/entries/{*path}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/credentials/{id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/environments/{id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/hooks/{id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/inventories/{id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/inventories/{id}/sources/{source_id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/me/sessions",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/me/sessions/{id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/me/tokens/{id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/projects/{id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/schedules/{id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/service-accounts/{id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/service-accounts/{id}/tokens/{token_id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/teams/{id}/members/{user_id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/template-groups/{id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/templates/{id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/users/{id}",
        shape: Shape::None,
    },
    Route {
        method: "DELETE",
        path: "/workflows/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/activity",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/admin/backup",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/admin/database/status",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/assistant",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/cache",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/cache/entries",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/credentials",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/credentials/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/dashboard",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/environments",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/environments/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/hooks",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/mail/deliveries",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/mail/status",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/hooks/deliveries",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/hooks/{id}/deliveries",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/inventories",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/inventories/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/inventories/{id}/groups",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/inventories/{id}/groups/{name}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/inventories/{id}/hosts",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/inventories/{id}/hosts/{name}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/inventories/{id}/hosts/{name}/history",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/inventories/{id}/sources/{source_id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/jobs",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/jobs/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/jobs/{id}/ansible",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/jobs/{id}/events",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/jobs/{id}/output",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/maintenance",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/me",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/me/sessions",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/me/tokens",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/organizations",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/organizations/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/overview",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/plugins",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/projects",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/projects/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/projects/{id}/contents",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/runner",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/runner/preflight",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/schedules",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/service-accounts",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/service-accounts/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/service-accounts/{id}/tokens",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/settings",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/teams",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/teams/{id}/members",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/template-groups",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/template-groups/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/templates",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/templates/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/templates/{id}/schedules",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/users",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/users/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/version",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/workflow-jobs",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/workflow-jobs/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/workflows",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/workflows/{id}",
        shape: Shape::None,
    },
    Route {
        method: "GET",
        path: "/workflows/{id}/schedules",
        shape: Shape::None,
    },
];

pub fn strict_routes() -> impl Iterator<Item = &'static Route> {
    ROUTES
        .iter()
        .filter(|route| matches!(route.shape, Shape::Strict(_)))
}

pub fn strict_body(route: &Route) -> Value {
    match route.shape {
        Shape::Strict(build) => build(),
        _ => Value::Null,
    }
}

pub fn source_files() -> Vec<PathBuf> {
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

pub fn collect_routes(text: &str, found: &mut BTreeSet<(String, String)>) {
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
        for method in ["get", "post", "put", "patch", "delete"] {
            if chain.contains(&format!("{method}(")) {
                found.insert((method.to_uppercase(), path.to_string()));
            }
        }
        rest = &args[end..];
    }
}

pub fn function_body<'a>(text: &'a str, name: &str) -> &'a str {
    let header = format!("fn {name}(");
    let start = text.find(&header).expect("route function");
    let body_start = start + text[start..].find('{').expect("function body") + 1;
    let mut depth = 1usize;
    for (index, ch) in text[body_start..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &text[body_start..body_start + index];
                }
            }
            _ => {}
        }
    }
    &text[body_start..]
}

pub fn function_routes(text: &str, name: &str) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    collect_routes(function_body(text, name), &mut found);
    found
}

pub fn http_source() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/http/mod.rs");
    std::fs::read_to_string(path).expect("http source")
}

pub fn protected_read_paths() -> Vec<String> {
    let source = http_source();
    let body = function_body(&source, "is_protected_read");
    let mut paths = Vec::new();
    let mut rest = body;
    while let Some(open) = rest.find('"') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('"') else { break };
        let value = &after[..close];
        if value.starts_with('/') {
            paths.push(value.to_string());
        }
        rest = &after[close + 1..];
    }
    paths
}

pub fn registered_routes() -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    for file in source_files() {
        let text = std::fs::read_to_string(&file).expect("route source");
        if file.ends_with(Path::new("src/http/mod.rs")) {
            found.extend(function_routes(&text, "api_routes"));
            found.extend(function_routes(&text, "public_routes"));
        } else {
            collect_routes(&text, &mut found);
        }
    }
    found
}

#[test]
fn registry_matches_registered_routes() {
    let registered = registered_routes();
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
