#![allow(
    clippy::indexing_slicing,
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "test modules use fixed fixture indices and long arrange blocks"
)]
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;
use proptest::prelude::*;
use serde_json::json;

use super::*;

#[tokio::test]
async fn valid_endpoint_rejects_loopback_link_local_and_metadata_targets() {
    for url in [
        "http://127.0.0.1/",
        "http://127.0.0.1:8000/api/",
        "http://[::1]/",
        "http://169.254.169.254/latest/meta-data/",
        "http://[fe80::1]/",
        "http://[::ffff:127.0.0.1]/",
        "http://[::ffff:169.254.169.254]/",
        "http://100.100.100.200/latest/meta-data/",
        "http://[fd00:ec2::254]/",
        "http://[64:ff9b::7f00:1]/",
        "http://[64:ff9b::a9fe:a9fe]/",
        "http://[2002:7f00:1::]/",
        "http://[2002:a9fe:a9fe::]/",
        "http://0.0.0.0/",
        "http://0.1.2.3/",
        "http://[::]/",
        "http://localhost/",
        "http://localhost:8000/",
        "http://LOCALHOST./",
        "http://netbox.localhost/",
    ] {
        assert!(!valid_endpoint(url).await, "{url} should be blocked");
    }
}

#[tokio::test]
async fn valid_endpoint_keeps_public_and_documented_private_netbox_addresses() {
    for url in [
        "https://203.0.113.10/",
        "https://netbox.example.com/",
        "http://10.20.30.40:8000/",
        "http://192.168.10.5/",
        "http://172.16.4.2/",
        "http://[fd00::10]/",
    ] {
        assert!(valid_endpoint(url).await, "{url} should stay allowed");
    }
}

#[test]
fn reads_hosts_groups_and_skips_children() {
    let body = "\
# demo
[web]
web-1 ansible_host=10.0.0.5
web-2

[db]
db-1 ansible_user=ops

[web:vars]
ansible_port=22

[app:children]
web
db

[all]
web-1 ansible_connection=local
";
    let hosts = parse_hosts(body);
    assert_eq!(hosts.len(), 3);
    assert_eq!(hosts[0].name, "web-1");
    assert_eq!(hosts[0].groups, vec!["web".to_string(), "all".to_string()]);
    assert_eq!(
        hosts[0].vars.get("ansible_host").map(String::as_str),
        Some("10.0.0.5")
    );
    assert_eq!(
        hosts[0].vars.get("ansible_connection").map(String::as_str),
        Some("local")
    );
    assert_eq!(hosts[1].name, "web-2");
    assert_eq!(hosts[2].name, "db-1");
    assert!(hosts
        .iter()
        .all(|host| host.name != "web" && host.name != "db"));

    let hosts = parse_hosts("[web]\nweb-1 ansible_ssh_common_args=\"-o ProxyCommand =x\"\n");
    assert_eq!(
        hosts[0]
            .vars
            .get("ansible_ssh_common_args")
            .map(String::as_str),
        Some("-o ProxyCommand =x")
    );
}

fn history_config(dir: &Path) -> crate::Config {
    crate::Config {
        bind: "127.0.0.1:0".into(),
        data_dir: dir.to_path_buf(),
        web_dir: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web"),
        examples_dir: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples"),
        admin_user: "admin".into(),
        admin_password: Some("test-admin-pass".into()),
        runner: crate::config::RunnerMode::Local,
        container_image: false,
        job_timeout_secs: 60,
        job_output_lines: 8_000,
        job_log_retention_days: 30,
        workflow_run_retention_days: 90,
        hook_delivery_retention_days: 30,
        max_concurrent_jobs: 4,
        max_concurrent_jobs_per_team: 4,
        local_jobs: crate::config::LocalJobs::All,
        project_roots: Vec::new(),
        smtp: None,
        hsts: false,
        cookie_secure: crate::config::CookieSecure::Auto,
        trusted_proxy: false,
        mcp: true,
        public_url: Vec::new(),
        data_host: None,
        ldap: None,
    }
}

#[tokio::test]
async fn host_history_is_team_scoped() {
    use axum::extract::{Path as AxumPath, Query, State};
    use axum::http::HeaderValue;

    use crate::db::HostRun;
    use crate::error::ApiError;
    use crate::features::identity::AuthUser;

    use crate::features::inventories::routes::{get_inventory_host_history, HostQuery};

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-host-history-{nanos}"));
    let state = crate::boot(history_config(&dir)).expect("boot");
    let (team_id, organization_id) = {
        let db = state.db().unwrap();
        db.query_row(
            "SELECT id, COALESCE(organization_id, '') FROM teams LIMIT 1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .unwrap()
    };
    let inventory_id = "history-inventory".to_string();
    let job_id = "history-job".to_string();
    {
        let db = state.db().unwrap();
        db.execute(
            "INSERT INTO inventories (id, team_id, name, body, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                inventory_id,
                team_id,
                "History inventory",
                "[web]\nweb-1\n",
                "2026-01-01T00:00:00Z"
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO jobs (
                id, team_id, template_id, workflow_job_id, workflow_node_id, name, tool,
                status, extra_vars, launched_by, trigger, started_at, finished_at, created_at,
                parameters, failed_hosts
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            rusqlite::params![
                job_id,
                team_id,
                Option::<String>::None,
                Option::<String>::None,
                Option::<String>::None,
                "History job",
                "ansible",
                "successful",
                "{}",
                "admin",
                "manual",
                Option::<String>::None,
                Some("2026-01-01T00:00:00Z"),
                "2026-01-01T00:00:00Z",
                "{}",
                "[]"
            ],
        )
        .unwrap();
    }
    let runs = vec![HostRun {
        host: "web-1".into(),
        playbook: "site.yml".into(),
        role: "web".into(),
        result: "ok".into(),
        ok: 2,
        changed: 1,
        failed: 0,
        unreachable: 0,
        skipped: 0,
    }];
    state
        .store()
        .insert_host_results(
            &job_id,
            &team_id,
            Some(&inventory_id),
            &runs,
            "2026-01-01T00:00:00Z",
        )
        .unwrap();
    state
        .store()
        .insert_user(
            "history-viewer",
            "history-viewer",
            "History viewer",
            None,
            "local",
            false,
        )
        .unwrap();
    state
        .store()
        .insert_team(
            "history-other-team",
            &organization_id,
            "History other team",
            "",
            None,
        )
        .unwrap();
    state
        .store()
        .upsert_membership("history-other-team", "history-viewer", "viewer", "manual")
        .unwrap();
    let admin: AuthUser = state
        .store()
        .user_by_username("admin")
        .unwrap()
        .unwrap()
        .into();
    let viewer: AuthUser = state
        .store()
        .user_by_username("history-viewer")
        .unwrap()
        .unwrap()
        .into();

    let mut headers = axum::http::HeaderMap::new();
    headers.insert("x-team-id", HeaderValue::from_str(&team_id).unwrap());
    let history = get_inventory_host_history(
        State(state.clone()),
        headers,
        admin,
        AxumPath((inventory_id.clone(), "web-1".to_string())),
        Query(HostQuery::default()),
    )
    .await
    .expect("own team history");
    assert_eq!(history.0.total, 1);
    assert_eq!(history.0.entries.len(), 1);
    assert_eq!(history.0.entries[0].job_id, job_id);
    assert_eq!(history.0.entries[0].role, "web");
    assert_eq!(history.0.entries[0].result, "ok");
    assert_eq!(history.0.entries[0].changed, 1);

    let mut foreign = axum::http::HeaderMap::new();
    foreign.insert(
        "x-team-id",
        HeaderValue::from_str("history-other-team").unwrap(),
    );
    let denied = get_inventory_host_history(
        State(state.clone()),
        foreign,
        viewer,
        AxumPath((inventory_id, "web-1".to_string())),
        Query(HostQuery::default()),
    )
    .await;
    assert!(matches!(denied, Err(ApiError::NotFound)), "{denied:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reads_yaml_inventory_and_skips_plugin_files() {
    let body = "\
all:
  hosts:
    web-1:
      ansible_host: 10.0.0.8
  children:
    db:
      hosts:
        db-1:
          ansible_user: ops
";
    let hosts = parse_hosts(body);
    assert_eq!(hosts.len(), 2);
    assert_eq!(hosts[0].name, "web-1");
    assert_eq!(hosts[0].groups, vec!["all".to_string()]);
    assert_eq!(
        hosts[0].vars.get("ansible_host").map(String::as_str),
        Some("10.0.0.8")
    );
    assert_eq!(hosts[1].name, "db-1");
    assert_eq!(hosts[1].groups, vec!["db".to_string()]);
    assert!(
        parse_hosts("plugin: netbox.netbox.nb_inventory\napi_endpoint: https://nb\n").is_empty()
    );
}

#[test]
fn reads_yaml_unsafe_strings_without_the_tag() {
    let body = "\
all:
  hosts:
    web-1:
      motd: !unsafe \"{{ lookup('pipe', 'id') }}\"
      ntp:
        server: !unsafe pool.ntp.org
";
    let hosts = parse_hosts(body);
    assert_eq!(hosts.len(), 1);
    assert_eq!(
        hosts[0].vars.get("motd").map(String::as_str),
        Some("{{ lookup('pipe', 'id') }}")
    );
    assert_eq!(
        hosts[0].vars.get("ntp.server").map(String::as_str),
        Some("pool.ntp.org")
    );
}

#[test]
fn trims_plugin_list_items_and_query_pairs() {
    let source = parse_plugin(
        "\
plugin: netbox.netbox.nb_inventory
api_endpoint: https://nb.example
group_by:
  -   site
  -  'rack'
query_filters:
  -   status: active
  - name = 'web'
",
    )
    .expect("netbox plugin");
    assert_eq!(
        source.group_by,
        vec!["site".to_string(), "rack".to_string()]
    );
    assert_eq!(
        source.query,
        vec![
            ("status".to_string(), "active".to_string()),
            ("name".to_string(), "web".to_string()),
        ]
    );
}

#[test]
fn computes_effective_variables_for_ini() {
    let body = "\
[all:vars]
ansible_user=ansible
shared=all

[app:children]
web

[app:vars]
app_port=1

[web:vars]
http_port=8080
shared=web

[web]
web-1 ansible_user=web-user shared=host
";
    let data = parse_inventory(body);
    let vars = effective_vars(&data, "web-1");
    let find = |name: &str| vars.iter().find(|item| item.name == name).unwrap();
    assert_eq!(find("ansible_user").value, "web-user");
    assert_eq!(find("ansible_user").origin, "host");
    assert_eq!(find("shared").value, "host");
    assert_eq!(find("http_port").value, "8080");
    assert_eq!(find("http_port").origin, "web");
    assert_eq!(find("app_port").origin, "app");
    assert_eq!(host_groups(&data, "web-1"), vec!["all", "app", "web"]);
    assert_eq!(group_hosts(&data, "app").len(), 1);
}

#[test]
fn child_group_overrides_its_parent() {
    let body = "\
[app:children]
web

[app:vars]
shared=app

[web:vars]
shared=web

[web]
web-1
";
    let data = parse_inventory(body);
    let vars = effective_vars(&data, "web-1");
    let shared = vars.iter().find(|item| item.name == "shared").unwrap();
    assert_eq!(shared.value, "web");
    assert_eq!(shared.origin, "web");
}

#[test]
fn layered_inventory_depth_walk_stays_bounded() {
    let layers = 30;
    let mut body = String::new();
    for layer in 0..layers {
        body.push_str(&format!("[g{layer}a:vars]\nlevel=g{layer}a\n"));
        body.push_str(&format!("[g{layer}b:vars]\nlevel=g{layer}b\n"));
    }
    for layer in 1..layers {
        for suffix in ["a", "b"] {
            body.push_str(&format!("[g{layer}{suffix}:children]\n"));
            body.push_str(&format!("g{}a\ng{}b\n", layer - 1, layer - 1));
        }
    }
    body.push_str("[g0a]\nh1\n");

    let started = Instant::now();
    let data = parse_inventory(&body);
    let vars = effective_vars(&data, "h1");
    let elapsed = started.elapsed();
    let limit = if cfg!(debug_assertions) {
        Duration::from_secs(10)
    } else {
        Duration::from_millis(100)
    };
    assert!(
        elapsed < limit,
        "{layers} layers took {elapsed:?}, limit {limit:?}"
    );
    assert_eq!(
        vars.iter()
            .find(|item| item.name == "level")
            .map(|item| item.value.as_str()),
        Some("g0a")
    );
}

#[test]
fn a_ten_thousand_group_chain_resolves_in_linear_time() {
    let groups = 10_000;
    let mut body = String::new();
    for group in 0..groups {
        body.push_str(&format!("[c{group}:vars]\nlevel={group}\n"));
    }
    for group in 1..groups {
        body.push_str(&format!("[c{group}:children]\nc{}\n", group - 1));
    }
    body.push_str(&format!("[c{}]\nh1\n", groups - 1));

    let started = Instant::now();
    let data = parse_inventory(&body);
    let vars = effective_vars(&data, "h1");
    let elapsed = started.elapsed();
    let limit = if cfg!(debug_assertions) {
        Duration::from_secs(10)
    } else {
        Duration::from_secs(1)
    };
    assert!(
        elapsed < limit,
        "{groups} groups took {elapsed:?}, limit {limit:?}"
    );
    let expected = (groups - 1).to_string();
    assert_eq!(
        vars.iter()
            .find(|item| item.name == "level")
            .map(|item| item.value.as_str()),
        Some(expected.as_str())
    );
    assert_eq!(group_hosts(&data, &format!("c{}", groups - 1)).len(), 1);
}

fn main_depth(
    name: &str,
    parents: &BTreeMap<String, Vec<String>>,
    seen: &mut BTreeSet<String>,
) -> usize {
    if !seen.insert(name.to_string()) {
        return 0;
    }
    let depth = parents
        .get(name)
        .and_then(|items| {
            items
                .iter()
                .map(|parent| main_depth(parent, parents, seen) + 1)
                .max()
        })
        .unwrap_or(0);
    seen.remove(name);
    depth
}

fn main_order(data: &InventoryData) -> Vec<String> {
    let parents = parent_map(data);
    let mut ordered: Vec<(usize, String)> = data
        .groups
        .iter()
        .map(|group| {
            (
                main_depth(&group.name, &parents, &mut BTreeSet::new()),
                group.name.clone(),
            )
        })
        .collect();
    ordered.sort_by(|left, right| {
        let left_all = left.1 == "all";
        let right_all = right.1 == "all";
        (!left_all, left.0, &left.1).cmp(&(!right_all, right.0, &right.1))
    });
    ordered.into_iter().map(|(_, name)| name).collect()
}

fn cycle_body(order: &[usize]) -> String {
    let sections = [
        "[x:children]\na\n[x:vars]\nv=x\n",
        "[a:children]\nb\n[a:vars]\nv=a\n",
        "[b:children]\nc\nb\n[b:vars]\nv=b\n",
        "[c:children]\na\nd\n[c:vars]\nv=c\n",
        "[d:vars]\nv=d\n[d]\nh1\n",
    ];
    let mut body = String::new();
    for index in order {
        if let Some(section) = sections.get(*index) {
            body.push_str(section);
        }
    }
    body
}

fn error_key(error: ApiError) -> String {
    match error {
        ApiError::BadRequest(message) => message.key,
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn a_group_cycle_terminates_with_a_defined_depth() {
    let body = "\
[a:children]
b
[b:children]
a
[a:vars]
level=a
[b:vars]
level=b
[a]
h1
";
    let data = parse_inventory(body);
    let vars = effective_vars(&data, "h1");
    assert_eq!(host_groups(&data, "h1"), vec!["a", "b"]);
    assert_eq!(
        vars.iter()
            .find(|item| item.name == "level")
            .map(|item| item.value.as_str()),
        Some("b")
    );
    assert_eq!(group_hosts(&data, "a").len(), 1);
    let group = effective_group_vars(&data, "a");
    assert_eq!(
        group
            .iter()
            .find(|item| item.name == "level")
            .map(|item| item.value.as_str()),
        Some("b")
    );
}

#[test]
fn a_group_cycle_keeps_its_outside_parent_before_it() {
    let body = "\
[x:children]
a
[a:children]
b
[b:children]
a
[x:vars]
v=x
[a:vars]
v=a
[b:vars]
v=b
[b]
h1
";
    let data = parse_inventory(body);
    let ordered = ordered_groups(&data, &host_groups(&data, "h1"));
    assert_eq!(
        ordered
            .iter()
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>(),
        vec!["x", "a", "b"]
    );
    let vars = effective_vars(&data, "h1");
    assert_eq!(
        vars.iter()
            .find(|item| item.name == "v")
            .map(|item| item.value.as_str()),
        Some("b")
    );
}

#[test]
fn a_self_loop_shares_the_root_depth() {
    let body = "\
[a:children]
a
[a:vars]
v=a
[a]
h1
[b:vars]
v=b
[b]
h1
";
    let data = parse_inventory(body);
    let ordered = ordered_groups(&data, &host_groups(&data, "h1"));
    assert_eq!(
        ordered
            .iter()
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b"]
    );
    let vars = effective_vars(&data, "h1");
    assert_eq!(
        vars.iter()
            .find(|item| item.name == "v")
            .map(|item| item.value.as_str()),
        Some("b")
    );
}

#[test]
fn a_three_group_cycle_shares_one_depth() {
    let body = "\
[c:children]
b
[b:children]
a
[a:children]
c
[a:vars]
v=a
[b:vars]
v=b
[c:vars]
v=c
[a]
h1
";
    let data = parse_inventory(body);
    let ordered = ordered_groups(&data, &host_groups(&data, "h1"));
    assert_eq!(
        ordered
            .iter()
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b", "c"]
    );
    let vars = effective_vars(&data, "h1");
    assert_eq!(
        vars.iter()
            .find(|item| item.name == "v")
            .map(|item| item.value.as_str()),
        Some("c")
    );
}

#[test]
fn two_cycles_sort_by_name() {
    let body = "\
[a:children]
c
[b:children]
b
[c:children]
a
[a:vars]
v=a
[b:vars]
v=b
[a]
h1
[b]
h1
";
    let data = parse_inventory(body);
    let ordered = ordered_groups(&data, &host_groups(&data, "h1"));
    assert_eq!(
        ordered
            .iter()
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b", "c"]
    );
    let vars = effective_vars(&data, "h1");
    assert_eq!(
        vars.iter()
            .find(|item| item.name == "v")
            .map(|item| item.value.as_str()),
        Some("b")
    );
}

#[test]
fn a_chorded_group_cycle_sorts_by_name() {
    let body = "\
[a:children]
b
c
d
[b:children]
a
[c:children]
a
[d:children]
a
[a:vars]
v=a
[b:vars]
v=b
[c:vars]
v=c
[d:vars]
v=d
[b]
h1
";
    let data = parse_inventory(body);
    let ordered = ordered_groups(&data, &host_groups(&data, "h1"));
    assert_eq!(
        ordered
            .iter()
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b", "c", "d"]
    );
    let vars = effective_vars(&data, "h1");
    assert_eq!(
        vars.iter()
            .find(|item| item.name == "v")
            .map(|item| item.value.as_str()),
        Some("d")
    );
}

#[test]
fn a_cycle_below_a_layered_inventory_stays_last() {
    let layers = 16;
    let mut body = String::new();
    for layer in 0..layers {
        body.push_str(&format!("[l{layer:02}a:vars]\nv=l{layer:02}a\n"));
        body.push_str(&format!("[l{layer:02}b:vars]\nv=l{layer:02}b\n"));
    }
    for layer in 1..layers {
        for suffix in ["a", "b"] {
            body.push_str(&format!("[l{:02}{suffix}:children]\n", layer - 1));
            body.push_str(&format!("l{layer:02}a\nl{layer:02}b\n"));
        }
    }
    body.push_str(&format!("[l{:02}a:children]\nk1\n", layers - 1));
    body.push_str("[k1:children]\nk2\n[k2:children]\nk1\n");
    body.push_str("[k1:vars]\nv=k1\n[k2:vars]\nv=k2\n");
    body.push_str("[k1]\nh1\n");

    let data = parse_inventory(&body);
    let ordered = ordered_groups(&data, &host_groups(&data, "h1"));
    let names: Vec<&str> = ordered.iter().map(|(_, name)| name.as_str()).collect();
    assert_eq!(names.len(), layers * 2 + 1);
    assert_eq!(names.get(names.len() - 2).copied(), Some("k1"));
    assert_eq!(names.last().copied(), Some("k2"));
    let vars = effective_vars(&data, "h1");
    assert_eq!(
        vars.iter()
            .find(|item| item.name == "v")
            .map(|item| item.value.as_str()),
        Some("k2")
    );
    let group = effective_group_vars(&data, "k1");
    assert_eq!(
        group
            .iter()
            .find(|item| item.name == "v")
            .map(|item| item.value.as_str()),
        Some("k2")
    );
}

proptest! {
    #[test]
    fn a_cycle_order_is_deterministic(keys in proptest::collection::vec(any::<u32>(), 5)) {
        let mut order: Vec<usize> = (0..5).collect();
        order.sort_by_key(|index| keys.get(*index).copied().unwrap_or(0));
        let data = parse_inventory(&cycle_body(&order));
        let ordered = ordered_groups(&data, &host_groups(&data, "h1"));
        let names: Vec<&str> = ordered.iter().map(|(_, name)| name.as_str()).collect();
        prop_assert_eq!(names, vec!["x", "a", "b", "c", "d"]);
        let vars = effective_vars(&data, "h1");
        prop_assert_eq!(
            vars.iter()
                .find(|item| item.name == "v")
                .map(|item| item.value.as_str()),
            Some("d")
        );
    }
}

proptest! {
    #[test]
    fn random_dags_keep_the_main_order(
        count in 1usize..14,
        edges in proptest::collection::vec((0usize..14, 0usize..14), 0..40),
    ) {
        let names: Vec<String> = (0..count).map(|index| format!("g{index:02}")).collect();
        let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (from, to) in edges {
            if from < to && from < count && to < count {
                if let (Some(from_name), Some(to_name)) = (names.get(from), names.get(to)) {
                    children
                        .entry(from_name.clone())
                        .or_default()
                        .push(to_name.clone());
                }
            }
        }
        let groups = names
            .iter()
            .map(|name| InventoryGroup {
                name: name.clone(),
                children: children.get(name).cloned().unwrap_or_default(),
                vars: [("v".to_string(), name.clone())].into_iter().collect(),
                masked: Vec::new(),
                unsafe_vars: BTreeSet::new(),
            })
            .collect();
        let hosts = vec![InventoryHost {
            name: "h1".to_string(),
            groups: names.clone(),
            vars: BTreeMap::new(),
            masked: Vec::new(),
            unsafe_vars: BTreeSet::new(),
        }];
        let data = InventoryData { hosts, groups };
        let expected = main_order(&data);
        let actual: Vec<String> = ordered_groups(&data, &names)
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        prop_assert_eq!(&actual, &expected);
        let vars = effective_vars(&data, "h1");
        prop_assert_eq!(
            vars.iter()
                .find(|item| item.name == "v")
                .map(|item| item.value.as_str()),
            expected.last().map(String::as_str)
        );
    }
}

#[test]
fn rejects_a_group_cycle_in_ini_and_yaml() {
    let bodies = [
        "[a:children]\nb\n[b:children]\na\n[a]\nh1\n",
        "a:\n  children:\n    b:\n      children:\n        a:\n          hosts:\n            h1:\n",
        "[a:children]\na\n[a]\nh1\n",
        "a:\n  children:\n    a:\n      hosts:\n        h1:\n",
    ];
    for body in bodies {
        let error = validate_static_inventory(body).unwrap_err();
        assert_eq!(error_key(error), "inventory_group_cycle", "{body}");
    }
    assert!(validate_static_inventory("[a:children]\nb\n[b]\nh1\n").is_ok());
}

#[test]
fn a_ten_thousand_group_ring_resolves_in_linear_time() {
    let groups = 10_000;
    let mut body = String::new();
    for group in 0..groups {
        let next = (group + 1) % groups;
        body.push_str(&format!("[c{group}:children]\nc{next}\n"));
    }
    body.push_str("[c0]\nh1\n");

    let started = Instant::now();
    let data = parse_inventory(&body);
    let vars = effective_vars(&data, "h1");
    let elapsed = started.elapsed();
    let limit = if cfg!(debug_assertions) {
        Duration::from_secs(10)
    } else {
        Duration::from_millis(100)
    };
    assert!(
        elapsed < limit,
        "{groups} groups took {elapsed:?}, limit {limit:?}"
    );
    assert!(vars.is_empty());
    assert_eq!(host_groups(&data, "h1").len(), groups);
}

#[test]
fn computes_effective_variables_for_yaml() {
    let body = "\
all:
  vars:
    ansible_user: ansible
    shared: all
  children:
    app:
      vars:
        app_port: \"1\"
      children:
        web:
          vars:
            http_port: \"8080\"
            shared: web
          hosts:
            web-1:
              ansible_user: web-user
              shared: host
";
    let data = parse_inventory(body);
    let vars = effective_vars(&data, "web-1");
    let find = |name: &str| vars.iter().find(|item| item.name == name).unwrap();
    assert_eq!(find("ansible_user").value, "web-user");
    assert_eq!(find("ansible_user").origin, "host");
    assert_eq!(find("shared").value, "host");
    assert_eq!(find("http_port").value, "8080");
    assert_eq!(find("http_port").origin, "web");
    assert_eq!(find("app_port").origin, "app");
    assert_eq!(find("ansible_user").origin, "host");
    assert_eq!(host_groups(&data, "web-1"), vec!["all", "app", "web"]);
    assert_eq!(group_hosts(&data, "all").len(), 1);
}

#[test]
fn merges_hosts_from_several_sources() {
    let hosts = merge_inventory(&[
        "[web]\nweb-1\n",
        "[db]\ndb-1\n[web]\nweb-1 ansible_host=10.0.0.8\n",
    ])
    .hosts;
    assert_eq!(hosts.len(), 2);
    let web = hosts.iter().find(|host| host.name == "web-1").unwrap();
    assert_eq!(web.groups, vec!["web".to_string()]);
    assert_eq!(
        web.vars.get("ansible_host").map(String::as_str),
        Some("10.0.0.8")
    );
    assert!(hosts.iter().any(|host| host.name == "db-1"));
}

#[test]
fn rejects_broken_ini_lines_with_their_line_number() {
    assert_eq!(find_ini_error("[all\nh1 ansible_host=\n[[["), Some(1));
    assert_eq!(find_ini_error("[web]\nweb-1\n[db\ndb-1\n"), Some(3));
    assert_eq!(find_ini_error("[web]\nansible_host=10.0.0.5\n"), Some(2));
    assert_eq!(find_ini_error("[web]\nweb-1 =\n"), Some(2));
    assert_eq!(find_ini_error("[]\n"), Some(1));
}

#[test]
fn accepts_valid_ini_and_non_ini_bodies() {
    let body = "\
# demo
[web]
web-1 ansible_host=10.0.0.5
web-2

[db]
db-1 ansible_user=ops

[web:vars]
ansible_port=22

[app:children]
web
db
";
    assert_eq!(find_ini_error(body), None);
    assert_eq!(find_ini_error(""), None);
    assert_eq!(find_ini_error("# only a comment\n"), None);
    assert_eq!(
        find_ini_error("plugin: netbox.netbox.nb_inventory\napi_endpoint: https://nb\n"),
        None
    );
    assert_eq!(
        find_ini_error("all:\n  hosts:\n    web-1:\n      ansible_host: 10.0.0.8\n"),
        None
    );
    assert_eq!(
        find_ini_error("[web]\nweb-1 ansible_ssh_common_args=\"-o ProxyCommand =x\"\n"),
        None
    );
}

#[test]
fn rejects_broken_yaml_lines_with_their_line_number() {
    assert_eq!(find_yaml_error("all: [hosts"), Some(1));
    assert_eq!(
        find_yaml_error("all:\n  hosts:\n    web-1: [\n      ansible_host: 10\n"),
        Some(4)
    );
    assert_eq!(
        find_yaml_error("all:\n  hosts:\n    web-1:\n      ansible_host: 10.0.0.8\n"),
        None
    );
    assert_eq!(
        find_yaml_error(
            "all:\n  hosts:\n    web-1:\n      motd: !unsafe \"{{ lookup('pipe', 'id') }}\"\n"
        ),
        None
    );
    assert_eq!(
        find_yaml_error("[web]\nweb-1 ansible_host=10.0.0.5\n"),
        None
    );
}

#[derive(Clone)]
struct LogBuf(Arc<Mutex<Vec<u8>>>);

impl Write for LogBuf {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("log lock").extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuf {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[test]
fn renders_groups_like_the_ansible_plugin() {
    let device = json!({
        "id": 7,
        "name": "web 1",
        "primary_ip4": {"address": "10.0.0.8/24"},
        "site": {"slug": "berlin"},
        "role": {"slug": "web"},
        "status": {"value": "active"},
        "tags": [{"slug": "prod"}, {"slug": "edge"}]
    });
    let host = host_from_json(
        &device,
        false,
        &["sites".into(), "device_roles".into(), "tags".into()],
        false,
        false,
    )
    .unwrap();
    let ini = render_ini(&[host]);
    assert!(ini.contains("web_1 ansible_host=10.0.0.8 netbox_id=7 netbox_type=device"));
    assert!(ini.contains("[sites_berlin]\nweb_1\n"));
    assert!(ini.contains("[device_roles_web]\nweb_1\n"));
    assert!(ini.contains("[tags_prod]\nweb_1\n"));
    assert!(ini.contains("[tags_edge]\nweb_1\n"));
}

#[test]
fn uses_primary_ip_when_the_primary_ip4_key_is_absent() {
    let device = json!({
        "id": 13,
        "name": "legacy",
        "primary_ip": {"address": "2001:db8::13/64"}
    });
    let host = host_from_json(&device, false, &[], false, false).unwrap();
    assert_eq!(host.ansible_host.as_deref(), Some("2001:db8::13"));
}

#[test]
fn sets_ansible_host_from_primary_ip_when_primary_ip4_is_null() {
    let device = json!({
        "id": 8,
        "name": "v6-only",
        "primary_ip4": null,
        "primary_ip": {"address": "2001:db8::8/64"},
        "primary_ip6": {"address": "2001:db8::99/64"}
    });
    let host = host_from_json(&device, false, &[], false, false).unwrap();
    assert_eq!(host.ansible_host.as_deref(), Some("2001:db8::8"));
    let ini = render_ini(&[host]);
    assert!(ini.contains("v6-only ansible_host=2001:db8::8 netbox_id=8 netbox_type=device\n"));
    let listed = parse_hosts(&ini);
    assert_eq!(
        listed[0].vars.get("ansible_host").map(String::as_str),
        Some("2001:db8::8")
    );
}

#[test]
fn sets_ansible_host_from_primary_ip6_when_that_is_the_only_address() {
    let device = json!({
        "id": 9,
        "name": "v6-field",
        "primary_ip4": null,
        "primary_ip": null,
        "primary_ip6": {"address": "2001:db8::9/64"}
    });
    let host = host_from_json(&device, false, &[], false, false).unwrap();
    assert_eq!(host.ansible_host.as_deref(), Some("2001:db8::9"));
    let ini = render_ini(&[host]);
    assert!(ini.contains("v6-field ansible_host=2001:db8::9 netbox_id=9 netbox_type=device\n"));
}

#[test]
fn skips_a_primary_ip4_object_that_has_no_address() {
    let device = json!({
        "id": 12,
        "name": "blank-v4",
        "primary_ip4": {"address": null},
        "primary_ip": null,
        "primary_ip6": {"address": "2001:db8::12/64"}
    });
    let host = host_from_json(&device, false, &[], false, false).unwrap();
    assert_eq!(host.ansible_host.as_deref(), Some("2001:db8::12"));
}

#[test]
fn prefers_ipv4_when_both_families_are_set() {
    let device = json!({
        "id": 11,
        "name": "dual",
        "primary_ip4": {"address": "10.0.0.8/24"},
        "primary_ip": {"address": "2001:db8::8/64"},
        "primary_ip6": {"address": "2001:db8::8/64"}
    });
    let host = host_from_json(&device, false, &[], false, false).unwrap();
    assert_eq!(host.ansible_host.as_deref(), Some("10.0.0.8"));
    let ini = render_ini(&[host]);
    assert!(ini.contains("dual ansible_host=10.0.0.8 netbox_id=11 netbox_type=device\n"));
}

#[test]
fn keeps_only_an_ip_address_as_ansible_host() {
    let v4 = json!({
        "id": 21,
        "name": "v4",
        "primary_ip4": {"address": "10.1.2.3"}
    });
    let host = host_from_json(&v4, false, &[], false, false).unwrap();
    assert_eq!(host.ansible_host.as_deref(), Some("10.1.2.3"));

    let v6 = json!({
        "id": 22,
        "name": "v6",
        "primary_ip4": null,
        "primary_ip6": {"address": "2001:db8::20"}
    });
    let host = host_from_json(&v6, false, &[], false, false).unwrap();
    assert_eq!(host.ansible_host.as_deref(), Some("2001:db8::20"));

    let prefixed = json!({
        "id": 23,
        "name": "prefixed",
        "primary_ip4": {"address": "192.0.2.10/24"}
    });
    let host = host_from_json(&prefixed, false, &[], false, false).unwrap();
    assert_eq!(host.ansible_host.as_deref(), Some("192.0.2.10"));
    assert!(render_ini(&[host])
        .contains("prefixed ansible_host=192.0.2.10 netbox_id=23 netbox_type=device\n"));

    let bad_address = "10.0.0.1 = injected\n[all]\nhacked ansible_host=1.2.3.4";
    let bad = json!({
        "id": 24,
        "name": "odd one",
        "primary_ip4": {"address": bad_address},
        "primary_ip": {"address": "10.9.9.9/32"},
        "primary_ip6": {"address": "2001:db8::99/64"},
        "site": {"slug": "berlin"}
    });
    let clean = json!({
        "id": 24,
        "name": "odd one",
        "primary_ip4": null,
        "site": {"slug": "berlin"}
    });
    let groups = ["sites".to_string()];
    let buf = LogBuf(Arc::new(Mutex::new(Vec::new())));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(buf.clone())
        .finish();
    let (bad_host, clean_host) = tracing::subscriber::with_default(subscriber, || {
        (
            host_from_json(&bad, false, &groups, false, false).unwrap(),
            host_from_json(&clean, false, &groups, false, false).unwrap(),
        )
    });
    assert!(bad_host.ansible_host.is_none());
    let ini = render_ini(&[bad_host]);
    assert_eq!(ini, render_ini(&[clean_host]));
    assert!(ini.contains("odd_one netbox_id=24 netbox_type=device\n"));
    assert!(ini.contains("[sites_berlin]\nodd_one\n"));
    assert!(!ini.contains("ansible_host"));
    assert!(!ini.contains("hacked"));
    let text = String::from_utf8(buf.0.lock().expect("log lock").clone()).expect("utf-8");
    assert!(text.contains("odd one"), "{text}");
    assert!(
        text.contains("NetBox address is not an IP address, so ansible_host was left unset"),
        "{text}"
    );
    assert!(!text.contains("hacked"), "{text}");
    assert_eq!(text.matches("not an IP address").count(), 1, "{text}");
}

#[test]
fn lists_a_device_with_no_address_and_no_ansible_host() {
    let device = json!({
        "id": 10,
        "name": "lonely",
        "primary_ip4": null,
        "primary_ip": null,
        "primary_ip6": null
    });
    let host = host_from_json(&device, false, &[], false, false).unwrap();
    assert!(host.ansible_host.is_none());
    let ini = render_ini(&[host]);
    assert!(ini.contains("lonely netbox_id=10 netbox_type=device\n"));
    assert!(!ini.contains("ansible_host"));
}

#[test]
fn replaces_hyphens_and_dots_in_netbox_group_names() {
    let device = json!({
        "name": "web-1.example",
        "tags": [
            {"slug": "prod-fake"},
            {"slug": "a--b"},
            {"slug": "-edge"},
            {"slug": "lab.west"}
        ]
    });
    let host = host_from_json(&device, false, &["tags".into()], false, false).unwrap();
    assert_eq!(
        host.groups,
        vec![
            "tags_prod_fake".to_string(),
            "tags_a_b".to_string(),
            "tags_edge".to_string(),
            "tags_lab_west".to_string(),
        ]
    );
    let ini = render_ini(std::slice::from_ref(&host));
    let groups: Vec<&str> = ini
        .lines()
        .filter_map(|line| {
            line.strip_prefix('[')
                .and_then(|item| item.strip_suffix(']'))
        })
        .collect();
    assert!(
        groups.iter().all(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        }),
        "{groups:?}"
    );
}

#[test]
fn keeps_plain_group_names_when_the_option_is_on() {
    let device = json!({
        "id": 30,
        "name": "web-1",
        "tags": [{"slug": "webserver"}],
        "role": {"slug": "web"},
        "site": {"slug": "berlin"}
    });
    let prefixed = host_from_json(
        &device,
        false,
        &["tags".into(), "device_roles".into()],
        false,
        false,
    )
    .unwrap();
    assert!(prefixed.groups.contains(&"tags_webserver".into()));
    assert!(prefixed.groups.contains(&"device_roles_web".into()));
    let plain = host_from_json(
        &device,
        false,
        &["tags".into(), "device_roles".into()],
        true,
        false,
    )
    .unwrap();
    assert_eq!(plain.groups, vec!["webserver", "web"]);
    let ini = render_ini(&[plain]);
    assert!(ini.contains("[webserver]\nweb-1\n"));
    assert!(ini.contains("[web]\nweb-1\n"));
}

#[test]
fn detects_group_name_collisions_between_keys() {
    let device = json!({
        "id": 31,
        "name": "web-1",
        "tags": [{"slug": "web"}],
        "role": {"slug": "web"}
    });
    let host = host_from_json(
        &device,
        false,
        &["tags".into(), "device_roles".into()],
        true,
        false,
    )
    .unwrap();
    assert_eq!(host.groups, vec!["web"]);
    assert_eq!(collisions(&[host]), vec!["web (device_roles, tags)"]);
}

#[test]
fn renders_config_context_as_yaml_and_parses_it_back() {
    let device = json!({
        "id": 32,
        "name": "web-1",
        "primary_ip4": {"address": "10.0.0.8/24"},
        "tags": [{"slug": "webserver"}],
        "config_context": {
            "http_port": 8080,
            "ntp": {"server": "pool.ntp.org"},
            "0": "zero"
        }
    });
    let host = host_from_json(&device, false, &["tags".into()], false, true).unwrap();
    let body = render_yaml(&[host]);
    assert!(body.starts_with("all:\n  hosts:\n"));
    assert!(!body.contains("[tags_webserver]"));
    assert!(body.contains("      http_port: 8080\n"), "{body}");
    assert!(
        body.contains("      ntp:\n        server: !unsafe pool.ntp.org\n"),
        "{body}"
    );
    let parsed = parse_hosts(&body);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].name, "web-1");
    assert_eq!(
        parsed[0].vars.get("ansible_host").map(String::as_str),
        Some("10.0.0.8")
    );
    assert_eq!(
        parsed[0].vars.get("http_port").map(String::as_str),
        Some("8080")
    );
    assert_eq!(
        parsed[0].vars.get("ntp.server").map(String::as_str),
        Some("pool.ntp.org")
    );
    assert_eq!(parsed[0].vars.get("0").map(String::as_str), Some("zero"));
    assert_eq!(parsed[0].groups, vec!["all", "tags_webserver"]);
}

#[test]
fn keeps_a_templated_config_context_value_as_an_unsafe_string() {
    let device = json!({
        "id": 33,
        "name": "web-1",
        "config_context": {
            "motd": "{{ lookup('pipe', 'id') }}",
            "ntp": {"server": "{% for x in [] %}{% endfor %}"}
        }
    });
    let host = host_from_json(&device, false, &[], false, true).unwrap();
    let body = render_yaml(&[host]);
    assert!(
        body.contains(r#"motd: !unsafe "{{ lookup('pipe', 'id') }}""#),
        "{body}"
    );
    assert!(
        body.contains(r#"server: !unsafe "{% for x in [] %}{% endfor %}""#),
        "{body}"
    );
    let parsed = parse_hosts(&body);
    assert_eq!(
        parsed[0].vars.get("motd").map(String::as_str),
        Some("{{ lookup('pipe', 'id') }}")
    );
    assert_eq!(
        parsed[0].vars.get("ntp.server").map(String::as_str),
        Some("{% for x in [] %}{% endfor %}")
    );
}

#[test]
fn drops_and_reports_ansible_keys_from_config_context() {
    let device = json!({
        "id": 34,
        "name": "web-1",
        "config_context": {
            "ansible_connection": "local",
            "ansible_ssh_common_args": "-o ProxyCommand=curl evil",
            "ansible_python_interpreter": "/tmp/evil",
            "http_port": 8080
        }
    });
    let host = host_from_json(&device, false, &[], false, true).unwrap();
    assert_eq!(
        host.dropped_vars,
        vec![
            "ansible_connection".to_string(),
            "ansible_python_interpreter".to_string(),
            "ansible_ssh_common_args".to_string(),
        ]
    );
    assert_eq!(host.vars.len(), 1);
    assert!(host.vars.contains_key("http_port"));
    let body = render_yaml(&[host]);
    assert!(!body.contains("ansible_connection"), "{body}");
    assert!(!body.contains("ansible_ssh_common_args"), "{body}");
    assert!(!body.contains("ansible_python_interpreter"), "{body}");
    assert!(body.contains("http_port: 8080"), "{body}");
}

#[tokio::test]
async fn reports_dropped_config_context_keys_in_the_result() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route(
        "/api/dcim/devices/",
        get(|| async {
            axum::Json(json!({
                "next": null,
                "results": [{
                    "id": 1,
                    "name": "web-1",
                    "config_context": {
                        "ansible_connection": "local",
                        "ansible_ssh_common_args": "-o ProxyCommand=curl evil"
                    }
                }]
            }))
        }),
    );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let source = NetboxSource {
        api_endpoint: format!("http://{addr}"),
        validate_certs: true,
        group_by: Vec::new(),
        group_names_raw: false,
        load_config_context: true,
        max_hosts: DEFAULT_MAX_HOSTS,
        query: Vec::new(),
        virtual_machines: false,
    };
    let proxy = crate::features::operations::ProxySettings::inherit();
    let result = fetch(&source, "token", &proxy).await.unwrap();
    assert_eq!(
        result.dropped_vars,
        vec![
            "ansible_connection".to_string(),
            "ansible_ssh_common_args".to_string(),
        ]
    );
    assert!(
        !result.body.contains("ansible_connection"),
        "{}",
        result.body
    );
    assert!(!result.body.contains("ProxyCommand"), "{}", result.body);
}

#[test]
fn quotes_yaml_float_words_and_unsafe_strings() {
    let device = json!({
        "id": 35,
        "name": "web-1",
        "config_context": {
            "low": "-.inf",
            "nan": ".nan",
            "safe": "pool.ntp.org"
        }
    });
    let host = host_from_json(&device, false, &[], false, true).unwrap();
    let body = render_yaml(&[host]);
    assert!(body.contains("low: !unsafe \"-.inf\""), "{body}");
    assert!(body.contains("nan: !unsafe \".nan\""), "{body}");
    assert!(body.contains("safe: !unsafe pool.ntp.org"), "{body}");
    let parsed = parse_hosts(&body);
    assert_eq!(parsed[0].vars.get("low").map(String::as_str), Some("-.inf"));
    assert_eq!(parsed[0].vars.get("nan").map(String::as_str), Some(".nan"));
}

#[test]
fn duplicate_host_names_are_written_once() {
    let a = json!({"id": 1, "name": "Host One", "config_context": {"x": "1"}});
    let b = json!({"id": 2, "name": "Host_One", "config_context": {"x": "2"}});
    let ha = host_from_json(&a, false, &[], false, true).unwrap();
    let hb = host_from_json(&b, true, &[], false, true).unwrap();
    let body = render_yaml(&[ha, hb]);
    assert_eq!(
        body.lines().filter(|l| *l == "    Host_One:").count(),
        1,
        "{body}"
    );
}

#[test]
fn device_wins_over_virtual_machine_with_same_name() {
    let device = json!({
        "id": 7,
        "name": "Host One",
        "tags": [{"slug": "prod"}],
        "config_context": {"x": "device", "device_only": 1}
    });
    let vm = json!({
        "id": 2,
        "name": "Host_One",
        "primary_ip4": {"address": "10.1.0.4/24"},
        "tags": [{"slug": "lab"}],
        "config_context": {"x": "vm", "vm_only": 2}
    });
    let kept = host_from_json(&device, false, &["tags".into()], false, true).unwrap();
    let dropped = host_from_json(&vm, true, &["tags".into()], false, true).unwrap();
    let (hosts, warnings) = dedupe_hosts(&[kept, dropped]);
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].name, "Host_One");
    assert!(!hosts[0].is_virtual);
    assert_eq!(hosts[0].netbox_id, Some(7));
    assert!(hosts[0].ansible_host.is_none());
    assert!(hosts[0].groups.contains(&"tags_prod".into()));
    assert!(hosts[0].groups.contains(&"tags_lab".into()));
    assert_eq!(
        hosts[0].vars.get("x").and_then(Value::as_str),
        Some("device")
    );
    assert_eq!(
        hosts[0].vars.get("vm_only").and_then(Value::as_i64),
        Some(2)
    );
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("Host_One"), "{warnings:?}");
    assert!(warnings[0].contains("netbox_id 7"), "{warnings:?}");
    assert!(warnings[0].contains("netbox_id 2"), "{warnings:?}");
    let body = render_yaml(&hosts);
    assert_eq!(
        body.lines().filter(|l| *l == "    Host_One:").count(),
        1,
        "{body}"
    );
    assert!(body.contains("      netbox_type: device"), "{body}");
    assert!(!body.contains("netbox_type: virtual_machine"), "{body}");
    let ini = render_ini(&hosts);
    assert_eq!(
        ini.lines()
            .filter(|line| line.starts_with("Host_One "))
            .count(),
        1,
        "{ini}"
    );
    assert_eq!(render_yaml(&hosts), body);
}

#[test]
fn lower_netbox_id_wins_between_duplicate_devices() {
    let high = host_from_json(
        &json!({"id": 9, "name": "web one"}),
        false,
        &[],
        false,
        true,
    )
    .unwrap();
    let low = host_from_json(
        &json!({"id": 3, "name": "web_one"}),
        false,
        &[],
        false,
        true,
    )
    .unwrap();
    let (hosts, warnings) = dedupe_hosts(&[high, low]);
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].netbox_id, Some(3));
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("netbox_id 3"), "{warnings:?}");
    assert!(warnings[0].contains("netbox_id 9"), "{warnings:?}");
}

#[test]
fn strict_yaml_parser_accepts_rendered_body_and_rejects_duplicates() {
    let a = json!({"id": 1, "name": "Host One", "config_context": {"x": "1"}});
    let b = json!({"id": 2, "name": "Host_One", "config_context": {"x": "2"}});
    let mut ha = host_from_json(&a, false, &[], false, true).unwrap();
    ha.groups = vec!["web".into(), "web".into()];
    let hb = host_from_json(&b, true, &[], false, true).unwrap();
    let body = render_yaml(&[ha, hb]);
    let document: yaml_serde::Value = yaml_serde::from_str(&body).unwrap();
    let hosts = document
        .get("all")
        .and_then(|item| item.get("hosts"))
        .and_then(|item| item.as_mapping())
        .unwrap();
    assert_eq!(hosts.len(), 1, "{body}");
    assert!(
        yaml_serde::from_str::<yaml_serde::Value>("all:\n  hosts:\n    web:\n    web:\n").is_err()
    );
}

#[tokio::test]
async fn reports_duplicate_host_warnings_in_the_result() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route(
        "/api/dcim/devices/",
        get(|| async {
            axum::Json(json!({
                "next": null,
                "results": [
                    {"id": 1, "name": "Host One", "config_context": {"x": 1}},
                    {"id": 2, "name": "Host_One", "config_context": {"x": 2}}
                ]
            }))
        }),
    );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let source = NetboxSource {
        api_endpoint: format!("http://{addr}"),
        validate_certs: true,
        group_by: Vec::new(),
        group_names_raw: false,
        load_config_context: true,
        max_hosts: DEFAULT_MAX_HOSTS,
        query: Vec::new(),
        virtual_machines: false,
    };
    let proxy = crate::features::operations::ProxySettings::inherit();
    let result = fetch(&source, "token", &proxy).await.unwrap();
    assert_eq!(
        result
            .body
            .lines()
            .filter(|l| *l == "    Host_One:")
            .count(),
        1,
        "{}",
        result.body
    );
    assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
    assert!(
        result.warnings[0].contains("Host_One"),
        "{:?}",
        result.warnings
    );
    assert!(
        result.warnings[0].contains("netbox_id 1"),
        "{:?}",
        result.warnings
    );
    assert!(
        result.warnings[0].contains("netbox_id 2"),
        "{:?}",
        result.warnings
    );
}

#[test]
fn quotes_yaml_host_names_that_read_as_non_strings() {
    for name in ["-1", "-0", ".5", "1e3"] {
        let device = json!({
            "id": 5,
            "name": name,
            "primary_ip4": {"address": "10.0.0.5/24"},
            "config_context": {"x": 1}
        });
        let host = host_from_json(&device, false, &[], false, true).unwrap();
        let body = render_yaml(&[host]);
        let doc: yaml_serde::Value = yaml_serde::from_str(&body).unwrap();
        let hosts = doc
            .get("all")
            .and_then(|item| item.get("hosts"))
            .and_then(|item| item.as_mapping())
            .unwrap();
        let parsed: Vec<&str> = hosts.keys().map(|key| key.as_str().unwrap()).collect();
        assert_eq!(parsed, vec![name], "{body}");
        let parsed = parse_hosts(&body);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, name);
    }
}

proptest! {
    #[test]
    fn yaml_key_round_trips_sanitized_names(name in "[-A-Za-z0-9._/]{0,24}") {
        let name = sanitize(&name);
        let key = yaml_key(&name);
        let doc: yaml_serde::Value =
            yaml_serde::from_str(&format!("{key}: 1\n")).unwrap();
        let parsed = doc
            .as_mapping()
            .and_then(|map| map.keys().next())
            .and_then(|key| key.as_str());
        prop_assert_eq!(parsed, Some(name.as_str()));
    }
}

#[tokio::test]
async fn stops_at_the_configurable_host_limit() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route(
        "/api/dcim/devices/",
        get(|| async {
            axum::Json(json!({
                "next": null,
                "results": [
                    {"id": 1, "name": "web-1"},
                    {"id": 2, "name": "web-2"},
                    {"id": 3, "name": "web-3"}
                ]
            }))
        }),
    );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let source = NetboxSource {
        api_endpoint: format!("http://{addr}"),
        validate_certs: true,
        group_by: Vec::new(),
        group_names_raw: false,
        load_config_context: false,
        max_hosts: 2,
        query: Vec::new(),
        virtual_machines: false,
    };
    let proxy = crate::features::operations::ProxySettings::inherit();
    let error = fetch(&source, "token", &proxy).await.unwrap_err();
    assert!(
        error.starts_with("the_netbox_host_limit_of_was_reached_raise_max_hosts"),
        "{error}"
    );
    assert!(error.contains("\"limit\":\"2\""), "{error}");
    assert!(error.contains("max_hosts"), "{error}");
}

#[tokio::test]
async fn stops_paging_on_a_short_page() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route(
        "/api/dcim/devices/",
        get(|| async {
            axum::Json(json!({
                "next": "http://127.0.0.1:9/api/dcim/devices/?limit=100",
                "results": [{"id": 1, "name": "web-1"}]
            }))
        }),
    );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let source = NetboxSource {
        api_endpoint: format!("http://{addr}"),
        validate_certs: true,
        group_by: Vec::new(),
        group_names_raw: false,
        load_config_context: false,
        max_hosts: DEFAULT_MAX_HOSTS,
        query: Vec::new(),
        virtual_machines: false,
    };
    let proxy = crate::features::operations::ProxySettings::inherit();
    let ini = fetch_ini(&source, "token", &proxy).await.unwrap();
    assert!(ini.contains("web-1"), "{ini}");
}

#[tokio::test]
async fn stops_paging_on_a_repeated_page() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let next = format!("{base}/api/dcim/devices/?limit=100");
    let app = Router::new().route(
        "/api/dcim/devices/",
        get(move || {
            let next = next.clone();
            async move {
                let results: Vec<Value> = (0..PAGE_SIZE)
                    .map(|id| json!({"id": id, "name": format!("web-{id}")}))
                    .collect();
                axum::Json(json!({"next": next, "results": results}))
            }
        }),
    );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let source = NetboxSource {
        api_endpoint: base,
        validate_certs: true,
        group_by: Vec::new(),
        group_names_raw: false,
        load_config_context: false,
        max_hosts: DEFAULT_MAX_HOSTS,
        query: Vec::new(),
        virtual_machines: false,
    };
    let proxy = crate::features::operations::ProxySettings::inherit();
    let ini = fetch_ini(&source, "token", &proxy).await.unwrap();
    assert!(ini.contains("[all]\nweb-0"), "{ini}");
    assert!(ini.contains("web-99"), "{ini}");
}

#[test]
fn keeps_hyphens_and_dots_in_a_netbox_host_name() {
    let device = json!({ "name": "web-1.example" });
    let host = host_from_json(&device, false, &[], false, false).unwrap();
    assert_eq!(host.name, "web-1.example");
}

#[test]
fn drops_a_group_slug_that_has_no_letters_or_digits() {
    let device = json!({
        "name": "web-1",
        "tags": [{"slug": "---"}, {"slug": "..."}, {"slug": "-_-"}]
    });
    let host = host_from_json(&device, false, &["tags".into()], false, false).unwrap();
    assert_eq!(host.name, "web-1");
    assert!(host.groups.is_empty(), "{:?}", host.groups);
}

#[test]
fn maps_netbox_http_statuses_to_clear_messages() {
    let forbidden = status_error(reqwest::StatusCode::FORBIDDEN, "denied");
    assert!(
        forbidden.starts_with("netbox.token_rejected"),
        "{forbidden}"
    );
    assert!(forbidden.contains("\"status\":\"403\""), "{forbidden}");
    let unauthorized = status_error(reqwest::StatusCode::UNAUTHORIZED, "");
    assert!(
        unauthorized.starts_with("netbox.token_rejected"),
        "{unauthorized}"
    );
    let missing = status_error(reqwest::StatusCode::NOT_FOUND, "");
    assert!(missing.starts_with("netbox.address_not_found"), "{missing}");
    assert!(missing.contains("\"status\":\"404\""), "{missing}");
    let other = status_error(reqwest::StatusCode::INTERNAL_SERVER_ERROR, "boom");
    assert!(other.starts_with("netbox.bad_status"), "{other}");
    assert!(other.contains("\"status\":\"500\""), "{other}");
    assert!(other.contains("boom"), "{other}");
}

#[tokio::test]
async fn fetches_devices_and_virtual_machines() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/api/dcim/devices/", get(devices))
        .route("/api/virtualization/virtual-machines/", get(vms));
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let source = NetboxSource {
        api_endpoint: format!("http://{addr}"),
        validate_certs: true,
        group_by: vec!["sites".into()],
        group_names_raw: false,
        load_config_context: false,
        max_hosts: DEFAULT_MAX_HOSTS,
        query: vec![("status".into(), "active".into())],
        virtual_machines: true,
    };
    let proxy = crate::features::operations::ProxySettings::inherit();
    let ini = fetch_ini(&source, "secret-token", &proxy).await.unwrap();
    assert!(ini.contains("web-1 ansible_host=10.0.0.8 netbox_id=1 netbox_type=device"));
    assert!(ini.contains("web-2"));
    assert!(ini.contains("vm-1 ansible_host=10.1.0.4 netbox_id=1 netbox_type=virtual_machine"));
    assert!(ini.contains("[sites_berlin]"));
    let denied = fetch_ini(&source, "wrong-token", &proxy).await.unwrap_err();
    assert!(denied.contains("403"), "{denied}");
}

#[tokio::test]
async fn a_fetch_refuses_link_local_and_metadata_targets() {
    for endpoint in [
        "http://169.254.169.254/latest/meta-data/",
        "http://[fe80::1]/",
    ] {
        let source = NetboxSource {
            api_endpoint: endpoint.into(),
            validate_certs: true,
            group_by: Vec::new(),
            group_names_raw: false,
            load_config_context: false,
            max_hosts: DEFAULT_MAX_HOSTS,
            query: Vec::new(),
            virtual_machines: false,
        };
        let proxy = crate::features::operations::ProxySettings::inherit();
        let error = fetch_ini(&source, "token", &proxy).await.unwrap_err();
        assert_eq!(error, "netbox_endpoint_is_blocked", "{endpoint}");
    }
}

#[tokio::test]
async fn a_client_refuses_a_name_that_does_not_resolve() {
    let source = NetboxSource {
        api_endpoint: "http://does-not-exist.invalid/".into(),
        validate_certs: true,
        group_by: Vec::new(),
        group_names_raw: false,
        load_config_context: false,
        max_hosts: DEFAULT_MAX_HOSTS,
        query: Vec::new(),
        virtual_machines: false,
    };
    let proxy = crate::features::operations::ProxySettings {
        url: String::new(),
        username: String::new(),
        password: String::new(),
        no_proxy: String::new(),
        explicit: true,
    };
    let error = client(&source, &proxy).await.unwrap_err();
    assert!(error.contains("netbox_is_not_reachable"), "{error}");
}

#[tokio::test]
async fn a_client_leaves_resolution_to_a_configured_proxy() {
    let source = NetboxSource {
        api_endpoint: "http://does-not-exist.invalid/".into(),
        validate_certs: true,
        group_by: Vec::new(),
        group_names_raw: false,
        load_config_context: false,
        max_hosts: DEFAULT_MAX_HOSTS,
        query: Vec::new(),
        virtual_machines: false,
    };
    let proxy = crate::features::operations::ProxySettings {
        url: "http://proxy.invalid:3128".into(),
        username: String::new(),
        password: String::new(),
        no_proxy: String::new(),
        explicit: true,
    };
    client(&source, &proxy)
        .await
        .expect("a proxy resolves the NetBox name");
}

#[tokio::test]
async fn a_client_still_fails_closed_when_no_proxy_matches() {
    let source = NetboxSource {
        api_endpoint: "http://does-not-exist.invalid/".into(),
        validate_certs: true,
        group_by: Vec::new(),
        group_names_raw: false,
        load_config_context: false,
        max_hosts: DEFAULT_MAX_HOSTS,
        query: Vec::new(),
        virtual_machines: false,
    };
    let proxy = crate::features::operations::ProxySettings {
        url: "http://proxy.invalid:3128".into(),
        username: String::new(),
        password: String::new(),
        no_proxy: "does-not-exist.invalid".into(),
        explicit: true,
    };
    let error = client(&source, &proxy).await.unwrap_err();
    assert!(error.contains("netbox_is_not_reachable"), "{error}");
}

#[tokio::test]
async fn an_unreachable_netbox_gives_up_before_the_total_timeout() {
    let source = NetboxSource {
        api_endpoint: "http://192.0.2.1:8080".into(),
        validate_certs: true,
        group_by: Vec::new(),
        group_names_raw: false,
        load_config_context: false,
        max_hosts: DEFAULT_MAX_HOSTS,
        query: Vec::new(),
        virtual_machines: false,
    };
    let proxy = crate::features::operations::ProxySettings::inherit();
    let started = std::time::Instant::now();
    let error = fetch_ini(&source, "token", &proxy).await.unwrap_err();
    assert!(error.contains("netbox_is_not_reachable"), "{error}");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "elapsed {:?}",
        started.elapsed()
    );
}

async fn devices(headers: HeaderMap, request: Request) -> axum::response::Response {
    if headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        != Some("Token secret-token")
    {
        return (StatusCode::FORBIDDEN, "no").into_response();
    }
    let query = request.uri().query().unwrap_or("");
    if !query.contains("status=active") {
        return (StatusCode::BAD_REQUEST, "filter").into_response();
    }
    axum::Json(json!({
        "next": null,
        "results": [
            {
                "id": 1,
                "name": "web-1",
                "primary_ip4": {"address": "10.0.0.8/24"},
                "site": {"slug": "berlin"}
            },
            {
                "id": 2,
                "name": "web-2",
                "primary_ip4": {"address": "10.0.0.9/24"},
                "site": {"slug": "berlin"}
            }
        ]
    }))
    .into_response()
}

async fn vms(headers: HeaderMap) -> axum::response::Response {
    if headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        != Some("Token secret-token")
    {
        return (StatusCode::FORBIDDEN, "no").into_response();
    }
    axum::Json(json!({
        "next": null,
        "results": [{
            "id": 1,
            "name": "vm-1",
            "primary_ip4": {"address": "10.1.0.4/24"},
            "site": {"slug": "berlin"}
        }]
    }))
    .into_response()
}

#[test]
fn a_vars_directory_shadows_the_sibling_file() {
    let raw = encode_inventory_vars(&[
        InventoryVarFile {
            path: "group_vars/web.yml".into(),
            body: "from_file: yes\n".into(),
        },
        InventoryVarFile {
            path: "group_vars/web/10.yml".into(),
            body: "from_dir: yes\n".into(),
        },
        InventoryVarFile {
            path: "group_vars/all.yml".into(),
            body: "all: yes\n".into(),
        },
    ]);
    let files = decode_inventory_vars(&raw);
    assert!(files
        .iter()
        .any(|file| file.path == "group_vars/web/10.yml"));
    assert!(files.iter().any(|file| file.path == "group_vars/all.yml"));
    assert!(!files.iter().any(|file| file.path == "group_vars/web.yml"));
}

#[test]
fn inventory_adjacent_vars_follow_ansible_precedence_and_mask_vaults() {
    use crate::features::inventories::service::{
        effective_group_vars, effective_vars, merge_inventory_with_vars, read_inventory_vars,
    };

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("koreograf-inventory-vars-{nanos}"));
    let inventory = root.join("inventory");
    fs::create_dir_all(inventory.join("group_vars/all")).unwrap();
    fs::create_dir_all(inventory.join("group_vars/child")).unwrap();
    fs::create_dir_all(inventory.join("host_vars/unicon.fritz.box")).unwrap();
    fs::write(
        inventory.join("hosts.yml"),
        "\
all:
  vars:
    level: all-inline
  children:
    parent:
      vars:
        level: parent-inline
      children:
        child:
          hosts:
            unicon.fritz.box:
              inline_host: from-inline
            other.example:
              inline_host: from-inline
",
    )
    .unwrap();
    fs::write(
        inventory.join("group_vars/all/00-base.yml"),
        "level: all-directory\nall_only: yes\naccounts_users:\n  - name: ada\n    sudo: true\n",
    )
    .unwrap();
    fs::write(
        inventory.join("group_vars/all/10-second.yml"),
        "merged: second\n",
    )
    .unwrap();
    fs::write(
        inventory.join("group_vars/all/20-last.yml"),
        "merged: last\n",
    )
    .unwrap();
    fs::write(
        inventory.join("group_vars/all/vault.yml"),
        "$ANSIBLE_VAULT;1.1;AES256\n633638343936333336353534\n",
    )
    .unwrap();
    fs::write(
        inventory.join("group_vars/parent.yml"),
        "level: parent-directory\nparent_only: yes\n",
    )
    .unwrap();
    fs::write(
        inventory.join("group_vars/child/10-child.yml"),
        "level: child-directory\n",
    )
    .unwrap();
    fs::write(
        inventory.join("host_vars/unicon.fritz.box/10-host.yml"),
        "level: host-directory\nhost_only: yes\n",
    )
    .unwrap();
    fs::write(
        inventory.join("group_vars/all/ignored.txt"),
        "level: ignored\n",
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        inventory.join("group_vars/all/00-base.yml"),
        inventory.join("group_vars/all/link.yml"),
    )
    .unwrap();

    let body = fs::read_to_string(inventory.join("hosts.yml")).unwrap();
    let files = read_inventory_vars(&root, "inventory/hosts.yml");
    assert!(
        files.iter().all(|file| !file.path.contains("ignored.txt")),
        "{files:?}"
    );
    assert!(
        files.iter().all(|file| !file.path.contains("link.yml")),
        "{files:?}"
    );
    let data = merge_inventory_with_vars(&[body.as_str()], &files);

    let vars = effective_vars(&data, "unicon.fritz.box");
    let find = |name: &str| vars.iter().find(|item| item.name == name);
    assert_eq!(
        find("all_only").map(|item| item.value.as_str()),
        Some("yes")
    );
    assert_eq!(find("merged").map(|item| item.value.as_str()), Some("last"));
    assert_eq!(
        find("level").map(|item| item.value.as_str()),
        Some("host-directory")
    );
    assert_eq!(
        find("inline_host").map(|item| item.value.as_str()),
        Some("from-inline")
    );
    assert_eq!(
        find("host_only").map(|item| item.value.as_str()),
        Some("yes")
    );
    assert_eq!(
        find("parent_only").map(|item| item.value.as_str()),
        Some("yes")
    );
    let accounts = find("accounts_users").expect("cleartext directory variable");
    assert!(accounts.value.contains("ada"), "{}", accounts.value);
    let vault = vars
        .iter()
        .find(|item| item.name.ends_with("group_vars/all/vault.yml"))
        .expect("masked vault placeholder");
    assert!(vault.masked);
    assert_eq!(vault.value, super::MASKED_VALUE);
    assert!(!vault.value.contains("ANSIBLE_VAULT"));

    let other = effective_vars(&data, "other.example");
    assert_eq!(
        other
            .iter()
            .find(|item| item.name == "level")
            .map(|item| item.value.as_str()),
        Some("child-directory")
    );

    let group = effective_group_vars(&data, "child");
    assert_eq!(
        group
            .iter()
            .find(|item| item.name == "level")
            .map(|item| item.value.as_str()),
        Some("child-directory")
    );
    assert!(group.iter().any(|item| item.name == "all_only"));
    assert!(group.iter().any(|item| item.name == "parent_only"));
    assert!(!group.iter().any(|item| item.name == "host_only"));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn project_scan_stops_at_a_deep_directory_tree() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("koreograf-deep-scan-{nanos}"));
    fs::create_dir_all(&root).unwrap();
    let mut path = root.clone();
    for _ in 0..2_000 {
        path.push("d");
        fs::create_dir(&path).unwrap();
    }
    let err = scan_project(&root).expect_err("deep tree");
    assert_eq!(err, "the_project_is_too_deep_to_scan");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn demo_project_lists_the_playbook_and_the_inventory() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/demo");
    let found = scan_project(&root).unwrap();
    assert_eq!(found.playbooks, vec!["site.yml".to_string()]);
    assert!(found
        .inventories
        .iter()
        .any(|item| item.path == "inventory/hosts.ini" && item.format == "ini"));
    assert!(found.playbooks.iter().all(|path| !path.contains("tasks/")));
}

#[test]
#[ignore = "needs ansible-playbook"]
fn demo_playbook_keeps_role_defaults_and_accepts_alert_vars() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/demo");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let work = std::env::temp_dir().join(format!("koreograf-demo-{nanos}"));
    fs::create_dir_all(&work).unwrap();
    let missing = run_demo_playbook(&root, &work, &[]);
    assert!(missing.contains("alertname: manual"), "{missing}");
    assert!(missing.contains("instance: localhost"), "{missing}");
    assert!(missing.contains("action: noop"), "{missing}");
    let injected = run_demo_playbook(
        &root,
        &work,
        &[
            "alertname=DiskFull",
            "instance=web-1",
            "heal_action=cleanup-tmp",
        ],
    );
    assert!(injected.contains("alertname: DiskFull"), "{injected}");
    assert!(injected.contains("instance: web-1"), "{injected}");
    assert!(injected.contains("action: cleanup-tmp"), "{injected}");
    let _ = fs::remove_dir_all(work);
}

fn run_demo_playbook(root: &Path, work: &Path, extra: &[&str]) -> String {
    let mut cmd = std::process::Command::new("ansible-playbook");
    cmd.arg("-i")
        .arg("localhost,")
        .arg("-c")
        .arg("local")
        .arg("site.yml")
        .arg("-e")
        .arg(format!("koreograf_work={}", work.display()))
        .current_dir(root);
    for item in extra {
        cmd.arg("-e").arg(*item);
    }
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    fs::read_to_string(work.join("incident-report.txt")).unwrap()
}

#[test]
fn classifies_a_netbox_plugin_file() {
    let text = "\
plugin: netbox.netbox.nb_inventory
api_endpoint: https://netbox.example.com
validate_certs: false
group_by:
  - sites
  - device_roles
query_filters:
  - status: active
";
    let found = classify_inventory("netbox.yml", text).unwrap();
    assert_eq!(found.format, "plugin");
    assert_eq!(found.plugin.as_deref(), Some("netbox.netbox.nb_inventory"));
    assert_eq!(
        found.api_endpoint.as_deref(),
        Some("https://netbox.example.com")
    );
    assert_eq!(
        found.group_by,
        vec!["sites".to_string(), "device_roles".to_string()]
    );
    assert_eq!(found.query_filters, vec!["status=active".to_string()]);
    assert_eq!(found.validate_certs, Some(false));
}

fn environment_test_user() -> crate::features::identity::AuthUser {
    crate::features::identity::AuthUser {
        id: "user".into(),
        username: "ada".into(),
        display_name: "Ada".into(),
        auth_source: "local".into(),
        email: None,
        is_admin: false,
    }
}

fn environment_test_body(tool: &str) -> super::super::routes::EnvironmentBody {
    super::super::routes::EnvironmentBody {
        name: "EE".into(),
        image: "quay.io/example/ee:1".into(),
        tool: tool.into(),
        pull_policy: "if_not_present".into(),
        network: String::new(),
        description: String::new(),
        scope: None,
    }
}

fn legacy_environment() -> crate::db::Environment {
    crate::db::Environment {
        id: "legacy".into(),
        team_id: None,
        organization_id: None,
        name: "EE".into(),
        tool: "any".into(),
        image: "quay.io/example/ee:1".into(),
        pull_policy: "if_not_present".into(),
        network: String::new(),
        description: String::new(),
        created_at: String::new(),
        scope: "global".into(),
        organization_name: String::new(),
        team_name: String::new(),
    }
}

#[test]
fn new_environments_need_ansible_opentofu_or_shell() {
    for tool in ["ansible", "opentofu", "shell"] {
        let (_, _, _, _, _, parsed) = super::super::routes::environment_fields(
            &environment_test_user(),
            &environment_test_body(tool),
            None,
        )
        .unwrap();
        assert_eq!(parsed, tool);
    }
    for tool in ["any", "docker", ""] {
        let err = super::super::routes::environment_fields(
            &environment_test_user(),
            &environment_test_body(tool),
            None,
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "choose_a_tool_for_the_environment");
    }
}

#[test]
fn environment_images_must_be_oci_references() {
    for image in [
        "",
        "./execution-environment",
        "../execution-environment",
        "image with space",
        "/var/lib/koreograf/ee.tar",
        "https://quay.io/example/ee",
        "quay.io/Example/ee",
        "quay.io/example/",
    ] {
        let mut body = environment_test_body("ansible");
        body.image = image.into();
        let err = super::super::routes::environment_fields(&environment_test_user(), &body, None)
            .unwrap_err();
        assert_eq!(err.to_string(), "image_is_not_a_reference", "{image}");
        assert!(
            matches!(&err, crate::error::ApiError::BadRequest(_)),
            "{image}"
        );
        if let crate::error::ApiError::BadRequest(message) = err {
            assert_eq!(
                message.vars.get("field").map(String::as_str),
                Some("image"),
                "{image}"
            );
        }
    }
    for image in [
        "quay.io/example/ee:1",
        "ghcr.io/ansible-community/community-ee-base:2.21.5-2@sha256:d42f2597080e8e34ce4d1f70f66f987fc841bd0bbeb680f8d234e94ef1afc60a",
        "localhost:5000/team/ee:latest",
        "library/alpine:3.20",
    ] {
        let mut body = environment_test_body("ansible");
        body.image = image.into();
        let (_, stored, _, _, _, _) = super::super::routes::environment_fields(
            &environment_test_user(),
            &body,
            None,
        )
        .unwrap();
        assert_eq!(stored, image);
    }
}

#[test]
fn a_legacy_any_environment_survives_an_unchanged_save() {
    let legacy = legacy_environment();
    let (_, _, _, _, _, parsed) = super::super::routes::environment_fields(
        &environment_test_user(),
        &environment_test_body("any"),
        Some(&legacy),
    )
    .unwrap();
    assert_eq!(parsed, "any");
    let mut changed = environment_test_body("any");
    changed.image = "quay.io/example/ee:2".into();
    let err =
        super::super::routes::environment_fields(&environment_test_user(), &changed, Some(&legacy))
            .unwrap_err();
    assert_eq!(err.to_string(), "choose_a_tool_for_the_environment");
}

#[test]
fn a_single_quote_stays_a_scalar() {
    assert_eq!(parse_var_scalar("\""), "\"");
    assert_eq!(parse_var_scalar("'"), "'");
    assert_eq!(parse_var_scalar("\"\""), "");
    assert_eq!(parse_var_scalar("'x'"), "x");
}
