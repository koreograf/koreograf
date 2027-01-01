#![allow(
    clippy::indexing_slicing,
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "test modules use fixed fixture indices and long arrange blocks"
)]
use crate::features::jobs::routes::events_for_page;

use super::*;
use crate::config::Config;
use std::path::PathBuf;

#[test]
fn prompt_spec_replaces_listed_fields_and_clears_blanks() {
    let base = json!({"job_type": "run", "tags": "ping", "limit": "web", "forks": 5, "diff": true});
    let merged = merge_prompt_spec(
        &base,
        &json!({"limit": "db", "tags": "", "skip_tags": "slow", "job_type": "check", "verbosity": 0}),
        "ansible",
    )
    .expect("merge");
    assert_eq!(merged["limit"], "db");
    assert_eq!(merged["job_type"], "check");
    assert_eq!(merged["skip_tags"], "slow");
    assert_eq!(merged["forks"], 5);
    assert_eq!(merged["diff"], true);
    assert!(merged.get("tags").is_none());
    assert!(merged.get("verbosity").is_none());
    let rejected = merge_prompt_spec(&base, &json!({"forks": 2}), "ansible").expect_err("forks");
    assert!(rejected.starts_with("unknown_launch_field"), "{rejected}");
}

#[test]
fn a_partial_prompt_keeps_the_unmentioned_template_fields() {
    let base = json!({"job_type": "run", "tags": "ping", "skip_tags": "slow", "limit": "web"});
    let merged = merge_prompt_spec(&base, &json!({"limit": "db"}), "ansible").expect("merge");
    assert_eq!(merged["limit"], "db");
    assert_eq!(merged["tags"], "ping");
    assert_eq!(merged["skip_tags"], "slow");
    assert_eq!(merged["job_type"], "run");
}

#[test]
fn prompt_spec_action_is_only_for_opentofu() {
    let base = json!({"action": "plan"});
    let merged = merge_prompt_spec(&base, &json!({"action": "apply"}), "opentofu").expect("apply");
    assert_eq!(merged["action"], "apply");
    let back = merge_prompt_spec(&merged, &json!({"action": "plan"}), "opentofu").expect("plan");
    assert_eq!(back["action"], "plan");

    for tool in ["ansible", "shell"] {
        let rejected =
            merge_prompt_spec(&base, &json!({"action": "apply"}), tool).expect_err("action");
        assert_eq!(rejected, "launch_fields_are_only_for_ansible");
    }
    for overlay in [
        json!({"action": "destroy"}),
        json!({"action": ""}),
        json!({"action": null}),
    ] {
        let rejected = merge_prompt_spec(&base, &overlay, "opentofu").expect_err("invalid action");
        assert_eq!(rejected, "action_is_plan_or_apply");
    }
    let unknown = merge_prompt_spec(&base, &json!({"limit": "db"}), "opentofu").expect_err("limit");
    assert_eq!(unknown, "launch_fields_are_only_for_ansible");
    let empty_base = json!({});
    let added = merge_prompt_spec(&empty_base, &json!({"action": "apply"}), "opentofu")
        .expect("action on an empty spec");
    assert_eq!(added, json!({"action": "apply"}));
}

fn template_without_environment() -> db::Template {
    db::Template {
        id: "template".into(),
        team_id: "team".into(),
        name: "Run".into(),
        description: String::new(),
        tool: "shell".into(),
        project_id: None,
        inventory_id: None,
        credential_id: None,
        environment_id: None,
        no_environment: true,
        entrypoint: "run.sh".into(),
        extra_vars: "{}".into(),
        spec: "{}".into(),
        created_at: db::now(),
        update_on_launch: false,
        admin_saved: true,
        prompt_on_launch: false,
        prompt_fields: "[]".into(),
        group_id: None,
        fact_cache: false,
        notify_recipients: "[]".into(),
        notify_events: "failed".into(),
    }
}

#[test]
fn a_migrated_no_environment_template_uses_the_tool_default_in_the_container() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-capture-env-{nanos}"));
    std::fs::create_dir_all(&dir).expect("dir");
    let conn =
        crate::backend::open(&crate::config::DatabaseConfig::Sqlite, &dir).expect("database");
    let template = template_without_environment();
    let kept = db::json_object(&capture_parameters(
        &*conn,
        &template,
        &json!({}),
        None,
        "tool-default",
        true,
    ));
    assert!(kept["environment_id"].is_null());
    let inherited = db::json_object(&capture_parameters(
        &*conn,
        &template,
        &json!({}),
        None,
        "tool-default",
        false,
    ));
    assert_eq!(inherited["environment_id"], "tool-default");
    drop(conn);
    let _ = std::fs::remove_dir_all(dir);
}

fn config(dir: &std::path::Path) -> Config {
    Config {
        bind: "127.0.0.1:0".into(),
        data_dir: dir.to_path_buf(),
        web_dir: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web"),
        examples_dir: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples"),
        admin_user: "admin".into(),
        admin_password: Some("test-admin-pass".into()),
        runner: RunnerMode::Local,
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
async fn relaunch_copies_parameters_and_limits_failed_hosts() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-relaunch-{nanos}"));
    let state = crate::boot(config(&dir)).expect("boot");
    let (template_id, team_id) = {
        let db = state.db().expect("db");
        db.query_row(
            "SELECT id, team_id FROM templates WHERE name = 'Self-Heal'",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .expect("template")
    };
    let inventory_id = {
        let db = state.db().expect("db");
        insert_inventory(&db, &team_id, false)
    };
    {
        let db = state.db().expect("db");
        crate::features::jobs::store::insert_job(
            &db,
            &db::Job {
                id: "src-failed".into(),
                team_id,
                template_id: Some(template_id),
                workflow_job_id: None,
                workflow_node_id: None,
                name: "Self-Heal".into(),
                tool: "ansible".into(),
                status: "failed".into(),
                extra_vars: r#"{"alertname":"manual"}"#.into(),
                launched_by: "admin".into(),
                trigger: "manual".into(),
                started_at: None,
                finished_at: Some(db::now()),
                created_at: db::now(),
                parameters: json!({
                    "template_name": "Self-Heal",
                    "tool": "ansible",
                    "inventory_id": inventory_id,
                    "entrypoint": "missing.yml",
                    "extra_vars": {"alertname": "manual"},
                    "spec": {"tags": "heal"},
                    "project_commit": "1234567",
                    "project_commit_full": "1234567890abcdef1234567890abcdef12345678"
                })
                .to_string(),
                failed_hosts: json!({"hosts": ["web-1", "db-1"], "recap": true}).to_string(),
            },
        )
        .expect("insert");
    }
    let copy = relaunch(
        &state,
        "src-failed",
        "admin",
        RelaunchOverrides {
            only_failed_hosts: true,
            ..Default::default()
        },
    )
    .expect("relaunch");
    let params = {
        let db = state.db().expect("db");
        let job = crate::features::jobs::store::job(&db, &copy)
            .expect("read")
            .expect("job");
        assert_eq!(job.trigger, "relaunch");
        assert_eq!(job.status, "pending");
        assert!(!job.parameters.contains("secret"));
        db::json_object(&job.parameters)
    };
    assert_eq!(params["spec"]["limit"], "web-1,db-1");
    assert_eq!(params["spec"]["tags"], "heal");
    assert_eq!(params["extra_vars"]["alertname"], "manual");
    assert!(params.get("project_commit").is_none());
    assert!(params.get("project_commit_full").is_none());
    {
        let db = state.db().expect("db");
        db.execute("UPDATE jobs SET tool = 'shell' WHERE id = 'src-failed'", [])
            .expect("tool");
    }
    for status in ["pending", "running"] {
        {
            let db = state.db().expect("db");
            db.execute(
                "UPDATE jobs SET status = ?1, finished_at = NULL WHERE id = ?2",
                (status, &copy),
            )
            .expect("status");
        }
        let running =
            relaunch(&state, &copy, "admin", RelaunchOverrides::default()).expect_err("unfinished");
        assert!(
            running
                .to_string()
                .contains("only_a_failed_or_canceled_job_can_be_relaunched"),
            "{status}: {running}"
        );
    }
    {
        let db = state.db().expect("db");
        db.execute(
            "UPDATE jobs SET status = 'successful', finished_at = '2026-01-01T00:00:00Z'
             WHERE id = ?1",
            [&copy],
        )
        .expect("status");
    }
    let shell = relaunch(
        &state,
        "src-failed",
        "admin",
        RelaunchOverrides {
            only_failed_hosts: true,
            ..Default::default()
        },
    )
    .expect_err("shell");
    assert!(shell.to_string().contains("ansible"), "{shell}");
    let again = relaunch(&state, &copy, "admin", RelaunchOverrides::default())
        .expect("a successful job can be relaunched");
    {
        let db = state.db().expect("db");
        let job = crate::features::jobs::store::job(&db, &again)
            .expect("read")
            .expect("job");
        assert_eq!(job.trigger, "relaunch");
        assert_eq!(db::json_object(&job.parameters)["source_job_id"], copy);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn relaunch_accepts_a_canceled_job_and_keeps_the_failed_host_limit() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-relaunch-canceled-{nanos}"));
    let state = crate::boot(config(&dir)).expect("boot");
    let (template_id, team_id) = {
        let db = state.db().expect("db");
        db.query_row(
            "SELECT id, team_id FROM templates WHERE name = 'Self-Heal'",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .expect("template")
    };
    let inventory_id = {
        let db = state.db().expect("db");
        insert_inventory(&db, &team_id, false)
    };
    let parameters = json!({
        "template_name": "Self-Heal",
        "tool": "ansible",
        "inventory_id": inventory_id,
        "entrypoint": "site.yml",
        "extra_vars": {"alertname": "canceled"},
        "spec": {"tags": "heal"}
    })
    .to_string();
    {
        let db = state.db().expect("db");
        crate::features::jobs::store::insert_job(
            &db,
            &db::Job {
                id: "src-canceled".into(),
                team_id: team_id.clone(),
                template_id: Some(template_id.clone()),
                workflow_job_id: None,
                workflow_node_id: None,
                name: "Self-Heal".into(),
                tool: "ansible".into(),
                status: "canceled".into(),
                extra_vars: r#"{"alertname":"canceled"}"#.into(),
                launched_by: "admin".into(),
                trigger: "manual".into(),
                started_at: None,
                finished_at: Some(db::now()),
                created_at: db::now(),
                parameters: parameters.clone(),
                failed_hosts: "[]".into(),
            },
        )
        .expect("insert canceled");
        crate::features::jobs::store::insert_job(
            &db,
            &db::Job {
                id: "src-canceled-hosts".into(),
                team_id,
                template_id: Some(template_id),
                workflow_job_id: None,
                workflow_node_id: None,
                name: "Self-Heal".into(),
                tool: "ansible".into(),
                status: "canceled".into(),
                extra_vars: r#"{"alertname":"canceled"}"#.into(),
                launched_by: "admin".into(),
                trigger: "manual".into(),
                started_at: None,
                finished_at: Some(db::now()),
                created_at: db::now(),
                parameters,
                failed_hosts: json!({"hosts": ["web-1"], "recap": true}).to_string(),
            },
        )
        .expect("insert hosts");
    }
    let empty = relaunch(
        &state,
        "src-canceled",
        "admin",
        RelaunchOverrides {
            only_failed_hosts: true,
            ..Default::default()
        },
    )
    .expect_err("no hosts");
    assert!(
        empty
            .to_string()
            .contains("no_failed_hosts_are_stored_for_this_job"),
        "{empty}"
    );
    let copy = relaunch(
        &state,
        "src-canceled",
        "admin",
        RelaunchOverrides::default(),
    )
    .expect("relaunch");
    {
        let db = state.db().expect("db");
        let job = crate::features::jobs::store::job(&db, &copy)
            .expect("read")
            .expect("job");
        assert_eq!(job.trigger, "relaunch");
        assert_eq!(job.status, "pending");
        let params = db::json_object(&job.parameters);
        assert_eq!(params["extra_vars"]["alertname"], "canceled");
        assert_eq!(params["spec"]["tags"], "heal");
        assert!(params["spec"].get("limit").is_none());
    }
    for status in ["pending", "running"] {
        {
            let db = state.db().expect("db");
            db.execute(
                "UPDATE jobs SET status = ?1, finished_at = NULL WHERE id = ?2",
                (status, &copy),
            )
            .expect("status");
        }
        let rejected =
            relaunch(&state, &copy, "admin", RelaunchOverrides::default()).expect_err(status);
        assert!(
            rejected
                .to_string()
                .contains("only_a_failed_or_canceled_job_can_be_relaunched"),
            "{status}: {rejected}"
        );
    }
    {
        let db = state.db().expect("db");
        db.execute(
            "UPDATE jobs SET status = 'successful', finished_at = '2026-01-01T00:00:00Z'
             WHERE id = ?1",
            [&copy],
        )
        .expect("status");
    }
    let successful =
        relaunch(&state, &copy, "admin", RelaunchOverrides::default()).expect("successful job");
    {
        let db = state.db().expect("db");
        let job = crate::features::jobs::store::job(&db, &successful)
            .expect("read")
            .expect("job");
        assert_eq!(job.trigger, "relaunch");
        assert_eq!(db::json_object(&job.parameters)["source_job_id"], copy);
    }
    let limited = relaunch(
        &state,
        "src-canceled-hosts",
        "admin",
        RelaunchOverrides {
            only_failed_hosts: true,
            ..Default::default()
        },
    )
    .expect("limit");
    {
        let db = state.db().expect("db");
        let job = crate::features::jobs::store::job(&db, &limited)
            .expect("read")
            .expect("job");
        let params = db::json_object(&job.parameters);
        assert_eq!(params["spec"]["limit"], "web-1");
        assert_eq!(params["spec"]["tags"], "heal");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "current_thread")]
async fn cancel_before_execution_counts_the_job_once() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-cancel-pending-{nanos}"));
    let state = crate::boot(config(&dir)).expect("boot");
    let (template_id, team_id) = {
        let db = state.db().expect("db");
        db.query_row(
            "SELECT id, team_id FROM templates WHERE name = 'Healthcheck'",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .expect("template")
    };
    let job_id = launch(
        &state,
        LaunchRequest {
            team_id,
            template_id,
            extra_vars: json!({}),
            launched_by: "admin".into(),
            trigger: "manual".into(),
            workflow_job_id: None,
            workflow_node_id: None,
            parameters_override: None,
            overrides: LaunchOverrides::default(),
        },
    )
    .expect("launch");
    cancel(&state, &job_id).expect("cancel");
    let text = state.metrics.render(&[], 0);
    assert!(
        text.contains(
            "koreograf_jobs_finished_total{tool=\"shell\",playbook=\"health.sh\",status=\"canceled\"} 1"
        ),
        "{text}"
    );
    assert!(!text.contains("koreograf_jobs_started_total{"), "{text}");
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    let text = state.metrics.render(&[], 0);
    assert!(
        text.contains(
            "koreograf_jobs_finished_total{tool=\"shell\",playbook=\"health.sh\",status=\"canceled\"} 1"
        ),
        "{text}"
    );
    assert!(!text.contains("} 2"), "{text}");
    assert!(!text.contains("koreograf_jobs_started_total{"), "{text}");
    {
        let db = state.db().expect("db");
        let job = crate::features::jobs::store::job(&db, &job_id)
            .expect("read")
            .expect("job");
        assert_eq!(job.status, "canceled");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "current_thread")]
async fn reconciliation_clears_cancel_and_observation_memory() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-reconcile-{nanos}"));
    let state = crate::boot(config(&dir)).expect("boot");
    let job_id = "reconciled-job";
    {
        let db = state.db().expect("db");
        db.execute(
            "INSERT INTO jobs (
                id, team_id, name, tool, status, extra_vars, launched_by, trigger,
                started_at, created_at
             ) VALUES (?1, 'team-recovery', 'Recovered', 'shell', 'running',
                '{}', 'admin', 'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [job_id],
        )
        .expect("job");
    }
    state
        .canceled
        .lock()
        .expect("canceled")
        .insert(job_id.to_string());
    state.metrics.begin(&crate::features::operations::JobMeta {
        job_id,
        team_id: "team-recovery",
        tool: "shell",
        playbook: "run.sh",
        template: "Recovered",
    });
    assert!(state.metrics.is_open(job_id));

    let interrupted = state.reconcile_interrupted().expect("reconcile");
    assert_eq!(interrupted.job_ids, vec![job_id.to_string()]);
    assert!(!state.canceled.lock().expect("canceled").contains(job_id));
    assert!(!state.metrics.is_open(job_id));
    {
        let db = state.db().expect("db");
        let (status, finished_at): (String, Option<String>) = db
            .query_row(
                "SELECT status, finished_at FROM jobs WHERE id = ?1",
                [job_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("job row");
        assert_eq!(status, "failed");
        assert!(finished_at.is_some());
    }
    let _ = std::fs::remove_dir_all(dir);
}

fn admins(dir: &std::path::Path, runner: RunnerMode) -> Config {
    let mut cfg = config(dir);
    cfg.local_jobs = crate::config::LocalJobs::Admins;
    cfg.runner = runner;
    cfg
}

fn team_of(state: &Shared) -> String {
    let db = state.db().expect("db");
    db.query_row("SELECT team_id FROM templates LIMIT 1", [], |row| {
        row.get(0)
    })
    .expect("team")
}

fn insert_shell(
    db: &rusqlite::Connection,
    team_id: &str,
    inventory_id: Option<&str>,
    script: &str,
) -> String {
    let id = Uuid::new_v4().to_string();
    crate::features::projects::store::insert_template(
        db,
        &db::Template {
            id: id.clone(),
            team_id: team_id.to_string(),
            name: format!("Inline {id}"),
            description: String::new(),
            tool: "shell".into(),
            project_id: None,
            inventory_id: inventory_id.map(str::to_string),
            credential_id: None,
            environment_id: None,
            no_environment: true,
            entrypoint: String::new(),
            extra_vars: "{}".into(),
            spec: json!({"script": script}).to_string(),
            created_at: db::now(),
            update_on_launch: false,
            admin_saved: true,
            prompt_on_launch: false,
            prompt_fields: "[]".into(),
            group_id: None,
            fact_cache: false,
            notify_recipients: "[]".into(),
            notify_events: "failed".into(),
        },
    )
    .expect("template");
    id
}

fn insert_inventory(db: &rusqlite::Connection, team_id: &str, admin_saved: bool) -> String {
    let id = Uuid::new_v4().to_string();
    crate::features::inventories::store::insert_inventory(
        db,
        &db::Inventory {
            id: id.clone(),
            team_id: team_id.to_string(),
            name: format!("Hosts {id}"),
            body: "[all]\nlocalhost ansible_connection=local\n".into(),
            created_at: db::now(),
            source_kind: "ini".into(),
            source_json: "{}".into(),
            credential_id: None,
            last_sync_at: String::new(),
            last_sync_status: String::new(),
            last_sync_by: String::new(),
            vars_json: "[]".into(),
            admin_saved,
        },
    )
    .expect("inventory");
    id
}

fn insert_override_workflow(
    db: &rusqlite::Connection,
    team_id: &str,
    template_id: &str,
    overrides: Value,
    admin_saved: bool,
) -> String {
    let id = Uuid::new_v4().to_string();
    let graph = json!({
        "nodes": [{
            "id": "run",
            "template_id": template_id,
            "name": "Run",
            "overrides": overrides
        }],
        "edges": []
    });
    crate::features::workflows::store::insert_workflow(
        db,
        &db::Workflow {
            id: id.clone(),
            team_id: team_id.to_string(),
            name: format!("Flow {id}"),
            description: String::new(),
            graph: graph.to_string(),
            created_at: db::now(),
            admin_saved,
            version: 1,
            notify_recipients: "[]".into(),
            notify_events: "failed".into(),
        },
    )
    .expect("workflow");
    id
}

async fn wait_workflow(state: &Shared, id: &str) -> String {
    for _ in 0..50 {
        if let Ok(db) = state.db() {
            if let Ok(Some(run)) = crate::features::workflows::store::workflow_job(&db, id) {
                if matches!(run.status.as_str(), "successful" | "failed" | "canceled") {
                    return run.status;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    "timeout".into()
}

fn jobs_for(state: &Shared, template_id: &str) -> i64 {
    let db = state.db().expect("db");
    db.query_row(
        "SELECT COUNT(*) FROM jobs WHERE template_id = ?1",
        [template_id],
        |row| row.get(0),
    )
    .expect("count")
}

#[tokio::test]
async fn an_operator_inventory_blocks_a_local_run() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-inv-release-{nanos}"));
    let state = crate::boot(admins(&dir, RunnerMode::Local)).expect("boot");
    let team_id = team_of(&state);
    let inventory_id = {
        let db = state.db().expect("db");
        insert_inventory(&db, &team_id, false)
    };
    let template_id = {
        let db = state.db().expect("db");
        insert_shell(&db, &team_id, Some(&inventory_id), "true")
    };
    let denied = launch(
        &state,
        LaunchRequest {
            team_id: team_id.clone(),
            template_id: template_id.clone(),
            extra_vars: json!({}),
            launched_by: "admin".into(),
            trigger: "manual".into(),
            workflow_job_id: None,
            workflow_node_id: None,
            parameters_override: None,
            overrides: LaunchOverrides::default(),
        },
    )
    .expect_err("operator inventory");
    assert!(
        denied
            .to_string()
            .contains("local_runs_are_limited_to_administrators"),
        "{denied}"
    );
    {
        let db = state.db().expect("db");
        db.execute(
            "UPDATE inventories SET admin_saved = 1 WHERE id = ?1",
            [&inventory_id],
        )
        .expect("release");
    }
    launch(
        &state,
        LaunchRequest {
            team_id,
            template_id,
            extra_vars: json!({}),
            launched_by: "admin".into(),
            trigger: "manual".into(),
            workflow_job_id: None,
            workflow_node_id: None,
            parameters_override: None,
            overrides: LaunchOverrides::default(),
        },
    )
    .expect("admin inventory");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_netbox_config_context_inventory_blocks_a_local_run() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-inv-context-{nanos}"));
    let state = crate::boot(admins(&dir, RunnerMode::Local)).expect("boot");
    let team_id = team_of(&state);
    let inventory_id = {
        let db = state.db().expect("db");
        insert_inventory(&db, &team_id, true)
    };
    let template_id = {
        let db = state.db().expect("db");
        db.execute(
            "UPDATE inventories SET source_kind = 'netbox', source_json = ?2 WHERE id = ?1",
            rusqlite::params![&inventory_id, r#"{"load_config_context":true}"#],
        )
        .expect("netbox source");
        insert_shell(&db, &team_id, Some(&inventory_id), "true")
    };
    let denied = launch(
        &state,
        LaunchRequest {
            team_id: team_id.clone(),
            template_id: template_id.clone(),
            extra_vars: json!({}),
            launched_by: "admin".into(),
            trigger: "manual".into(),
            workflow_job_id: None,
            workflow_node_id: None,
            parameters_override: None,
            overrides: LaunchOverrides::default(),
        },
    )
    .expect_err("config context inventory");
    assert!(
        denied
            .to_string()
            .contains("local_runs_are_limited_to_administrators"),
        "{denied}"
    );
    {
        let db = state.db().expect("db");
        db.execute(
            "UPDATE inventories SET source_json = ?2 WHERE id = ?1",
            rusqlite::params![&inventory_id, r#"{"load_config_context":false}"#],
        )
        .expect("plain source");
    }
    launch(
        &state,
        LaunchRequest {
            team_id,
            template_id,
            extra_vars: json!({}),
            launched_by: "admin".into(),
            trigger: "manual".into(),
            workflow_job_id: None,
            workflow_node_id: None,
            parameters_override: None,
            overrides: LaunchOverrides::default(),
        },
    )
    .expect("plain netbox inventory");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn an_operator_workflow_cannot_replace_a_local_shell_script() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-wf-shell-{nanos}"));
    let marker = dir.join("operator-script-ran");
    let state = crate::boot(admins(&dir, RunnerMode::Local)).expect("boot");
    let team_id = team_of(&state);
    let template_id = {
        let db = state.db().expect("db");
        insert_shell(&db, &team_id, None, "true")
    };
    let workflow_id = {
        let db = state.db().expect("db");
        let script = format!("touch '{}'", marker.display());
        insert_override_workflow(
            &db,
            &team_id,
            &template_id,
            json!({"spec": {"script": script}}),
            false,
        )
    };
    let run_id = launch_workflow(&state, &team_id, &workflow_id, json!({}), "admin", "manual")
        .expect("start");
    let status = wait_workflow(&state, &run_id).await;
    assert_eq!(status, "failed", "{status}");
    assert_eq!(jobs_for(&state, &template_id), 0);
    assert!(!marker.exists(), "operator script ran");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn an_admin_workflow_cannot_point_a_local_run_at_an_operator_inventory() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-wf-inv-{nanos}"));
    let state = crate::boot(admins(&dir, RunnerMode::Local)).expect("boot");
    let team_id = team_of(&state);
    let (template_id, workflow_id) = {
        let db = state.db().expect("db");
        let template_id = insert_shell(&db, &team_id, None, "true");
        let inventory_id = insert_inventory(&db, &team_id, false);
        let workflow_id = insert_override_workflow(
            &db,
            &team_id,
            &template_id,
            json!({"inventory_id": inventory_id}),
            true,
        );
        (template_id, workflow_id)
    };
    let run_id = launch_workflow(&state, &team_id, &workflow_id, json!({}), "admin", "manual")
        .expect("start");
    let status = wait_workflow(&state, &run_id).await;
    assert_eq!(status, "failed", "{status}");
    assert_eq!(jobs_for(&state, &template_id), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn relaunch_rejects_stored_parameters_the_template_does_not_have() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-relaunch-gate-{nanos}"));
    let marker = dir.join("stored-script-ran");
    let state = crate::boot(admins(&dir, RunnerMode::Auto)).expect("boot");
    let team_id = team_of(&state);
    let (template_id, environment_id) = {
        let db = state.db().expect("db");
        let template_id = insert_shell(&db, &team_id, None, "true");
        let environment_id: String = db
            .query_row("SELECT id FROM environments LIMIT 1", [], |row| row.get(0))
            .expect("environment");
        db.execute(
            "UPDATE templates SET environment_id = ?2 WHERE id = ?1",
            rusqlite::params![template_id, environment_id],
        )
        .expect("environment");
        (template_id, environment_id)
    };
    let script = format!("touch '{}'", marker.display());
    let stored = json!({
        "tool": "shell",
        "entrypoint": "",
        "spec": {"script": script},
        "environment_id": null,
        "extra_vars": {}
    })
    .to_string();
    {
        let db = state.db().expect("db");
        crate::features::jobs::store::insert_job(
            &db,
            &db::Job {
                id: "stored-shell".into(),
                team_id: team_id.clone(),
                template_id: Some(template_id.clone()),
                workflow_job_id: None,
                workflow_node_id: None,
                name: "Inline".into(),
                tool: "shell".into(),
                status: "failed".into(),
                extra_vars: "{}".into(),
                launched_by: "operator".into(),
                trigger: "manual".into(),
                started_at: None,
                finished_at: Some(db::now()),
                created_at: db::now(),
                parameters: stored,
                failed_hosts: "[]".into(),
            },
        )
        .expect("job");
    }
    let operator = relaunch(
        &state,
        "stored-shell",
        "operator",
        RelaunchOverrides::default(),
    )
    .expect_err("operator");
    assert!(
        operator
            .to_string()
            .contains("local_runs_are_limited_to_administrators"),
        "{operator}"
    );
    let admin = relaunch(
        &state,
        "stored-shell",
        "admin",
        RelaunchOverrides::default(),
    )
    .expect_err("admin");
    assert!(
        admin
            .to_string()
            .contains("local_runs_are_limited_to_administrators"),
        "{admin}"
    );
    assert!(!marker.exists(), "stored script ran");
    let matching = json!({
        "tool": "shell",
        "entrypoint": "",
        "spec": {"script": "true"},
        "environment_id": environment_id,
        "extra_vars": {}
    })
    .to_string();
    {
        let db = state.db().expect("db");
        db.execute(
            "UPDATE jobs SET parameters = ?1 WHERE id = 'stored-shell'",
            [&matching],
        )
        .expect("match");
    }
    relaunch(
        &state,
        "stored-shell",
        "admin",
        RelaunchOverrides::default(),
    )
    .expect("matching snapshot");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn an_admin_workflow_may_replace_a_local_shell_script() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-wf-admin-shell-{nanos}"));
    let state = crate::boot(admins(&dir, RunnerMode::Local)).expect("boot");
    let team_id = team_of(&state);
    let (template_id, workflow_id) = {
        let db = state.db().expect("db");
        let template_id = insert_shell(&db, &team_id, None, "true");
        let workflow_id = insert_override_workflow(
            &db,
            &team_id,
            &template_id,
            json!({"spec": {"script": ":"}}),
            true,
        );
        (template_id, workflow_id)
    };
    let run_id = launch_workflow(&state, &team_id, &workflow_id, json!({}), "admin", "manual")
        .expect("start");
    let status = wait_workflow(&state, &run_id).await;
    assert_eq!(status, "successful", "{status}");
    assert_eq!(jobs_for(&state, &template_id), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn relaunch_of_a_workflow_snapshot_needs_that_workflow_release() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-wf-relaunch-{nanos}"));
    let state = crate::boot(admins(&dir, RunnerMode::Local)).expect("boot");
    let team_id = team_of(&state);
    let workflow_id = {
        let db = state.db().expect("db");
        let template_id = insert_shell(&db, &team_id, None, "true");
        let workflow_id = insert_override_workflow(&db, &team_id, &template_id, json!({}), false);
        crate::features::workflows::store::insert_workflow_job(
            &db,
            &db::WorkflowJob {
                id: "wf-run".into(),
                workflow_id: Some(workflow_id.clone()),
                team_id: team_id.clone(),
                name: "Flow".into(),
                status: "failed".into(),
                extra_vars: "{}".into(),
                launched_by: "admin".into(),
                trigger: "manual".into(),
                created_at: db::now(),
                finished_at: Some(db::now()),
                graph: "{}".into(),
            },
        )
        .expect("workflow job");
        crate::features::jobs::store::insert_job(
            &db,
            &db::Job {
                id: "node-job".into(),
                team_id: team_id.clone(),
                template_id: Some(template_id),
                workflow_job_id: Some("wf-run".into()),
                workflow_node_id: Some("run".into()),
                name: "Inline".into(),
                tool: "shell".into(),
                status: "failed".into(),
                extra_vars: "{}".into(),
                launched_by: "workflow:wf-run".into(),
                trigger: "workflow".into(),
                started_at: None,
                finished_at: Some(db::now()),
                created_at: db::now(),
                parameters: json!({
                    "tool": "shell",
                    "entrypoint": "",
                    "spec": {"script": ":"},
                    "extra_vars": {}
                })
                .to_string(),
                failed_hosts: "[]".into(),
            },
        )
        .expect("job");
        workflow_id
    };
    let denied = relaunch(&state, "node-job", "admin", RelaunchOverrides::default())
        .expect_err("unreleased");
    assert!(
        denied
            .to_string()
            .contains("local_runs_are_limited_to_administrators"),
        "{denied}"
    );
    {
        let db = state.db().expect("db");
        db.execute(
            "UPDATE workflows SET admin_saved = 1 WHERE id = ?1",
            [&workflow_id],
        )
        .expect("release");
    }
    relaunch(&state, "node-job", "admin", RelaunchOverrides::default()).expect("released workflow");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_stored_shell_snapshot_does_not_run_on_the_controller() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-stored-run-{nanos}"));
    let marker = dir.join("runner-script-ran");
    let state = crate::boot(admins(&dir, RunnerMode::Auto)).expect("boot");
    let team_id = team_of(&state);
    let template_id = {
        let db = state.db().expect("db");
        let template_id = insert_shell(&db, &team_id, None, "true");
        let environment_id: String = db
            .query_row("SELECT id FROM environments LIMIT 1", [], |row| row.get(0))
            .expect("environment");
        db.execute(
            "UPDATE templates SET environment_id = ?2 WHERE id = ?1",
            rusqlite::params![template_id, environment_id],
        )
        .expect("environment");
        template_id
    };
    let script = format!("touch '{}'", marker.display());
    {
        let db = state.db().expect("db");
        crate::features::jobs::store::insert_job(
            &db,
            &db::Job {
                id: "bypass".into(),
                team_id,
                template_id: Some(template_id),
                workflow_job_id: None,
                workflow_node_id: None,
                name: "Inline".into(),
                tool: "shell".into(),
                status: "pending".into(),
                extra_vars: "{}".into(),
                launched_by: "admin".into(),
                trigger: "manual".into(),
                started_at: None,
                finished_at: None,
                created_at: db::now(),
                parameters: json!({
                    "tool": "shell",
                    "entrypoint": "",
                    "spec": {"script": script},
                    "environment_id": null,
                    "extra_vars": {}
                })
                .to_string(),
                failed_hosts: "[]".into(),
            },
        )
        .expect("job");
    }
    runner::execute(state.clone(), "bypass".into()).await;
    let (status, log) = {
        let db = state.db().expect("db");
        let job = crate::features::jobs::store::job(&db, "bypass")
            .expect("read")
            .expect("job");
        let events =
            crate::features::jobs::store::events_after(&db, "bypass", 0, 50).expect("events");
        let log = events
            .iter()
            .map(|event| event.line.clone())
            .collect::<Vec<_>>()
            .join("\n");
        (job.status, log)
    };
    assert_eq!(status, "failed", "{log}");
    assert!(
        log.contains("Local runs are limited to administrators."),
        "{log}"
    );
    assert!(!marker.exists(), "stored script ran");
    let _ = std::fs::remove_dir_all(dir);
}

fn page_state(tag: &str) -> crate::Shared {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-page-{tag}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    crate::boot(crate::Config {
        bind: "127.0.0.1:0".into(),
        data_dir: dir,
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
    })
    .expect("boot")
}

#[test]
fn job_page_and_download_keep_the_raw_log_only() {
    let state = page_state("structured-raw");
    {
        let db = state.db().unwrap();
        crate::features::jobs::store::insert_event(&db, "job", "stdout", "plain line").unwrap();
        crate::features::jobs::store::insert_event(
            &db,
            "job",
            crate::ansible_events::STREAM,
            r#"{"type":"host_result","host":"web-1","status":"failed"}"#,
        )
        .unwrap();
        crate::features::jobs::store::insert_event(&db, "job", "stdout", "after events").unwrap();
    }
    let events = events_for_page(state.store(), "job").unwrap();
    assert!(events
        .iter()
        .all(|event| event.stream != crate::ansible_events::STREAM));
    assert_eq!(
        events
            .iter()
            .map(|event| event.line.as_str())
            .collect::<Vec<_>>(),
        vec!["plain line", "after events"]
    );
    let download = crate::features::jobs::routes::render_job_output(state.store(), "job").unwrap();
    assert!(download.contains("plain line"));
    assert!(download.contains("after events"));
    assert!(!download.contains("host_result"));
    let structured =
        crate::features::jobs::routes::ansible_events_for_job(state.store(), "job").unwrap();
    assert_eq!(structured.len(), 1);
    let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
}

#[test]
fn tofu_events_stay_out_of_the_raw_log_and_keep_their_own_stream() {
    let state = page_state("tofu-raw");
    {
        let db = state.db().unwrap();
        crate::features::jobs::store::insert_event(&db, "job", "stdout", "init line").unwrap();
        crate::features::jobs::store::insert_event(
            &db,
            "job",
            crate::tofu_events::STREAM,
            r#"{"type":"planned_change","action":"create","addr":"terraform_data.web"}"#,
        )
        .unwrap();
        crate::features::jobs::store::insert_event(&db, "job", "stdout", "after events").unwrap();
    }
    let events = events_for_page(state.store(), "job").unwrap();
    assert!(events
        .iter()
        .all(|event| event.stream != crate::tofu_events::STREAM));
    assert_eq!(
        events
            .iter()
            .map(|event| event.line.as_str())
            .collect::<Vec<_>>(),
        vec!["init line", "after events"]
    );
    let download = crate::features::jobs::routes::render_job_output(state.store(), "job").unwrap();
    assert!(download.contains("init line"));
    assert!(download.contains("after events"));
    assert!(!download.contains("planned_change"));
    let structured =
        crate::features::jobs::routes::tofu_events_for_job(state.store(), "job").unwrap();
    assert_eq!(structured.len(), 1);
    let returned = serde_json::to_value(&structured).expect("json");
    assert_eq!(returned[0]["event"]["type"], "planned_change");
    assert_eq!(returned[0]["event"]["addr"], "terraform_data.web");
    assert!(
        crate::features::jobs::routes::ansible_events_for_job(state.store(), "job")
            .unwrap()
            .is_empty()
    );
    let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
}

#[test]
fn structured_events_do_not_count_toward_the_output_cap() {
    let state = page_state("tofu-bytes");
    {
        let db = state.db().unwrap();
        crate::features::jobs::store::insert_event(&db, "job", "stdout", "plain").unwrap();
        crate::features::jobs::store::insert_event(
            &db,
            "job",
            crate::ansible_events::STREAM,
            r#"{"type":"playbook_end"}"#,
        )
        .unwrap();
        crate::features::jobs::store::insert_event(
            &db,
            "job",
            crate::tofu_events::STREAM,
            r#"{"type":"planned_change","action":"create","addr":"terraform_data.web"}"#,
        )
        .unwrap();
    }
    assert_eq!(state.store().events_bytes("job").unwrap(), 6);
    let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
}

#[test]
fn shell_jobs_invent_no_structured_events() {
    let state = page_state("shell-raw");
    {
        let db = state.db().unwrap();
        crate::features::jobs::store::insert_event(&db, "job", "stdout", "shell line").unwrap();
    }
    assert!(
        crate::features::jobs::routes::tofu_events_for_job(state.store(), "job")
            .unwrap()
            .is_empty()
    );
    assert!(
        crate::features::jobs::routes::ansible_events_for_job(state.store(), "job")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        crate::features::jobs::routes::render_job_output(state.store(), "job").unwrap(),
        "shell line\n"
    );
    let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
}

#[test]
fn a_raw_line_between_the_page_reads_is_replayed_from_the_page_cursor() {
    let state = page_state("page-cursor");
    {
        let db = state.db().unwrap();
        crate::features::jobs::store::insert_event(&db, "job", "stdout", "page line").unwrap();
    }
    let page = events_for_page(state.store(), "job").unwrap();
    let cursor = page.last().map(|event| event.id).unwrap_or(0);
    assert!(cursor > 0);
    {
        let db = state.db().unwrap();
        crate::features::jobs::store::insert_event(&db, "job", "stdout", "late raw line").unwrap();
        crate::features::jobs::store::insert_event(
            &db,
            "job",
            crate::ansible_events::STREAM,
            r#"{"type":"play_start","play":"Site","index":1}"#,
        )
        .unwrap();
    }
    let structured =
        crate::features::jobs::routes::ansible_events_for_job(state.store(), "job").unwrap();
    assert_eq!(structured.len(), 1);
    let replay = state.store().events_all_after("job", cursor, 200).unwrap();
    let lines: Vec<&str> = replay.iter().map(|event| event.line.as_str()).collect();
    assert_eq!(
        lines,
        vec![
            "late raw line",
            r#"{"type":"play_start","play":"Site","index":1}"#
        ]
    );
    let ansible_id = replay
        .iter()
        .find(|event| event.stream == crate::ansible_events::STREAM)
        .map(|event| event.id)
        .expect("ansible row");
    let stale = state
        .store()
        .events_all_after("job", ansible_id, 200)
        .unwrap();
    assert!(stale.iter().all(|event| event.line != "late raw line"));
    let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
}

#[test]
fn a_job_without_structured_events_keeps_the_raw_log() {
    let state = page_state("no-structured");
    {
        let db = state.db().unwrap();
        crate::features::jobs::store::insert_event(&db, "job", "stdout", "tests ok").unwrap();
    }
    assert!(
        crate::features::jobs::routes::ansible_events_for_job(state.store(), "job")
            .unwrap()
            .is_empty()
    );
    let download = crate::features::jobs::routes::render_job_output(state.store(), "job").unwrap();
    assert_eq!(download, "tests ok\n");
    let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
}

#[test]
fn a_job_above_the_event_budget_still_returns_the_recap_chunks() {
    let state = page_state("stats-after-limit");
    {
        let db = state.db().unwrap();
        for index in 0..=crate::ansible_events::MAX_EVENTS {
            crate::features::jobs::store::insert_event(
                &db,
                "job",
                crate::ansible_events::STREAM,
                &format!(r#"{{"type":"task_start","task":"Task {index}","index":{index}}}"#),
            )
            .unwrap();
        }
        crate::features::jobs::store::insert_event(
            &db,
            "job",
            crate::ansible_events::STREAM,
            r#"{"type":"stats","total":5000,"part":19,"parts":19,"hosts":[{"host":"bulk-4999","ok":1,"failed":1,"changed":0,"unreachable":0,"skipped":0,"rescued":0,"ignored":0}]}"#,
        )
        .unwrap();
    }
    let structured =
        crate::features::jobs::routes::ansible_events_for_job(state.store(), "job").unwrap();
    assert_eq!(
        structured.len(),
        crate::ansible_events::MAX_EVENTS + 2,
        "the stats chunk arrives after the per-task cap"
    );
    let returned = serde_json::to_value(&structured).expect("json");
    let stats = returned
        .as_array()
        .expect("events")
        .iter()
        .filter(|item| item["event"]["type"] == "stats")
        .count();
    assert_eq!(stats, 1);
    let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
}

#[test]
fn job_page_keeps_the_start_and_the_end() {
    let state = page_state("head-tail");
    {
        let db = state.db().unwrap();
        for i in 1..=2_500 {
            crate::features::jobs::store::insert_event(&db, "job", "stdout", &format!("line-{i}"))
                .unwrap();
        }
    }
    let events = events_for_page(state.store(), "job").unwrap();
    let gaps: Vec<_> = events
        .iter()
        .filter(|event| event.stream == "gap")
        .collect();
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].line, "500");
    let lines: Vec<_> = events.iter().map(|event| event.line.as_str()).collect();
    assert_eq!(lines[0], "line-1");
    assert_eq!(lines[1_499], "line-1500");
    assert_eq!(*lines.last().unwrap(), "line-2500");
    assert!(!lines.contains(&"line-1600"));
    assert!(lines.contains(&"line-2001"));
    let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
}

#[test]
fn job_page_counts_only_this_jobs_omitted_events() {
    let state = page_state("gap-count");
    {
        let db = state.db().unwrap();
        for i in 1..=2_500 {
            crate::features::jobs::store::insert_event(&db, "job", "stdout", &format!("line-{i}"))
                .unwrap();
            crate::features::jobs::store::insert_event(
                &db,
                "other",
                "stdout",
                &format!("other-{i}"),
            )
            .unwrap();
        }
    }
    let events = events_for_page(state.store(), "job").unwrap();
    let gaps: Vec<_> = events
        .iter()
        .filter(|event| event.stream == "gap")
        .collect();
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].line, "500");
    assert_eq!(
        state
            .store()
            .events_count_between("job", 0, i64::MAX)
            .unwrap(),
        2_500
    );
    assert_eq!(
        state
            .store()
            .events_count_between("other", 0, i64::MAX)
            .unwrap(),
        2_500
    );
    assert!(events.iter().all(|event| !event.line.starts_with("other-")));
    let _ = std::fs::remove_dir_all(&state.cfg.data_dir);
}

#[test]
fn the_prune_visits_only_finished_jobs_with_events_in_batches() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-prune-batch-{nanos}"));
    std::fs::create_dir_all(&dir).expect("dir");
    let backend =
        crate::backend::open(&crate::config::DatabaseConfig::Sqlite, &dir).expect("database");
    let mut conn = backend.sqlite().expect("sqlite").lock().expect("lock");
    let cutoff = crate::db::minus_days(5).expect("cutoff");
    let old = crate::db::minus_days(10).expect("old");
    let recent = crate::db::now();
    let insert_job =
        |conn: &rusqlite::Connection, id: &str, status: &str, finished: Option<&str>| {
            conn.execute(
                "INSERT INTO jobs (
                id, team_id, name, tool, status, extra_vars, launched_by, trigger,
                started_at, finished_at, created_at
             ) VALUES (?1, 'team', 'Prune', 'shell', ?2, '{}', 'admin', 'manual',
                ?3, ?4, ?3)",
                rusqlite::params![id, status, old, finished],
            )
            .expect("job");
        };
    let insert_event = |conn: &rusqlite::Connection, id: &str| {
        conn.execute(
            "INSERT INTO job_events (job_id, ts, stream, line) VALUES (?1, ?2, 'stdout', 'line')",
            rusqlite::params![id, old],
        )
        .expect("event");
    };
    for index in 0..5 {
        let id = format!("old-events-{index}");
        insert_job(&conn, &id, "successful", Some(&old));
        insert_event(&conn, &id);
    }
    for index in 0..3 {
        insert_job(&conn, &format!("old-bare-{index}"), "failed", Some(&old));
    }
    insert_job(&conn, "old-running", "running", None);
    insert_event(&conn, "old-running");
    insert_job(&conn, "recent", "successful", Some(&recent));
    insert_event(&conn, "recent");

    let mut batches = 0;
    let mut jobs = 0;
    let mut events = 0;
    loop {
        let batch =
            crate::features::jobs::store::prune_job_logs(&mut conn, &cutoff, 2).expect("batch");
        if batch.job_ids.is_empty() {
            break;
        }
        assert!(batch.job_ids.len() <= 2);
        batches += 1;
        jobs += batch.job_ids.len();
        events += batch.events;
        assert!(batches < 10, "the batch loop did not stop");
    }
    assert_eq!(batches, 3);
    assert_eq!(jobs, 5);
    assert_eq!(events, 5);

    let again =
        crate::features::jobs::store::prune_job_logs(&mut conn, &cutoff, 2).expect("second pass");
    assert!(again.job_ids.is_empty());
    assert_eq!(again.events, 0);

    let bare = crate::features::jobs::store::job(&conn, "old-bare-0")
        .expect("job lookup")
        .expect("old job");
    assert_eq!(bare.status, "failed");
    assert!(bare
        .finished_at
        .as_deref()
        .is_some_and(|at| at < cutoff.as_str()));
    let running = crate::features::jobs::store::job(&conn, "old-running")
        .expect("job lookup")
        .expect("running job");
    assert_eq!(running.status, "running");

    drop(conn);
    drop(backend);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_prune_transaction_stays_within_the_row_bound() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-prune-bound-{nanos}"));
    std::fs::create_dir_all(&dir).expect("dir");
    let mut conn = crate::db::open(&dir.join("koreograf.db")).expect("database");
    let cutoff = crate::db::minus_days(5).expect("cutoff");
    let old = crate::db::minus_days(10).expect("old");
    let tx = conn.transaction().expect("transaction");
    tx.execute(
        "INSERT INTO jobs (
            id, team_id, name, tool, status, extra_vars, launched_by, trigger,
            started_at, finished_at, created_at
         ) VALUES ('bounded', 'team', 'Prune', 'shell', 'successful', '{}', 'admin',
            'manual', ?1, ?1, ?1)",
        rusqlite::params![old],
    )
    .expect("job");
    {
        let mut statement = tx
            .prepare(
                "INSERT INTO job_events (job_id, ts, stream, line)
                 VALUES ('bounded', ?1, 'stdout', ?2)",
            )
            .expect("statement");
        for index in 0..=crate::features::jobs::store::PRUNE_MAX_ROWS {
            statement
                .execute(rusqlite::params![old, format!("line-{index}")])
                .expect("event");
        }
    }
    tx.commit().expect("commit");

    let first =
        crate::features::jobs::store::prune_job_logs(&mut conn, &cutoff, 10).expect("first batch");
    assert_eq!(
        first.events,
        usize::try_from(crate::features::jobs::store::PRUNE_MAX_ROWS).expect("bound")
    );
    assert!(first.job_ids.is_empty());

    let second =
        crate::features::jobs::store::prune_job_logs(&mut conn, &cutoff, 10).expect("second batch");
    assert_eq!(second.events, 1);
    assert_eq!(second.job_ids, vec!["bounded".to_string()]);

    let third =
        crate::features::jobs::store::prune_job_logs(&mut conn, &cutoff, 10).expect("third batch");
    assert_eq!(third.events, 0);
    assert!(third.job_ids.is_empty());
    let left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM job_events WHERE job_id = 'bounded'",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(left, 0);

    drop(conn);
    let _ = std::fs::remove_dir_all(dir);
}

fn query_plan(conn: &rusqlite::Connection, sql: &str, params: &[&dyn rusqlite::ToSql]) -> String {
    let mut statement = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .expect("query plan");
    statement
        .query_map(params, |row| row.get::<_, String>(3))
        .expect("plan rows")
        .map(|line| line.expect("plan line"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_dashboard_and_glance_queries_use_their_indexes() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-overview-plan-{nanos}"));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let conn = crate::db::open(&dir.join("koreograf.db")).expect("database");
    conn.execute(
        "INSERT INTO teams (id, name, description, created_at)
         VALUES ('team', 'Plan', '', '2026-01-01T00:00:00Z')",
        [],
    )
    .expect("team");
    for index in 0..6 {
        conn.execute(
            "INSERT INTO templates (id, team_id, name, tool, created_at)
             VALUES (?1, 'team', ?2, 'ansible', '2026-01-01T00:00:00Z')",
            rusqlite::params![format!("tpl-{index}"), format!("Template {index}")],
        )
        .expect("template");
    }
    for index in 0..5000 {
        let status = match index % 50 {
            0 => "failed",
            1 => "canceled",
            2 => "running",
            3 => "pending",
            _ => "successful",
        };
        let stamp = crate::db::plus_secs(-600 * index);
        let (started, finished) = match status {
            "running" | "pending" => (None, None),
            _ => (Some(stamp.clone()), Some(stamp.clone())),
        };
        conn.execute(
            "INSERT INTO jobs (id, team_id, template_id, name, tool, status, extra_vars,
                launched_by, trigger, started_at, finished_at, created_at)
             VALUES (?1, 'team', ?2, ?1, 'ansible', ?3, '{}', 'admin', 'manual', ?4, ?5, ?6)",
            rusqlite::params![
                format!("job-{index}"),
                format!("tpl-{}", index % 6),
                status,
                started,
                finished,
                stamp
            ],
        )
        .expect("job");
    }
    for index in 0..1000 {
        let status = match index % 20 {
            0 => "running",
            1 => "failed",
            _ => "successful",
        };
        let stamp = crate::db::plus_secs(-600 * index);
        let finished = (status != "running").then(|| stamp.clone());
        conn.execute(
            "INSERT INTO workflow_jobs (id, workflow_id, team_id, name, status, extra_vars,
                launched_by, trigger, created_at, finished_at)
             VALUES (?1, NULL, 'team', ?1, ?2, '{}', 'admin', 'manual', ?3, ?4)",
            rusqlite::params![format!("run-{index}"), status, stamp, finished],
        )
        .expect("workflow run");
    }
    conn.execute("ANALYZE", []).expect("analyze");

    let cutoff = crate::db::plus_secs(-86_400);
    let buckets: Vec<String> = (0..14)
        .map(|day| crate::db::plus_secs(-86_400 * day))
        .collect();
    let mut dashboard_params: Vec<&dyn rusqlite::ToSql> = vec![&"team", &cutoff, &cutoff];
    dashboard_params.extend(buckets.iter().map(|bucket| bucket as &dyn rusqlite::ToSql));
    let plan = query_plan(
        &conn,
        &crate::features::jobs::store::dashboard_started_sql(buckets.len()),
        &dashboard_params,
    );
    assert!(plan.contains("idx_jobs_team_started"), "{plan}");
    let plan = query_plan(
        &conn,
        &crate::features::jobs::store::dashboard_finished_sql(
            crate::store::sql::Dialect::Sqlite,
            buckets.len(),
        ),
        &dashboard_params,
    );
    assert!(plan.contains("idx_jobs_team_finished"), "{plan}");
    assert!(!plan.contains("SCAN jobs"), "{plan}");

    let plan = query_plan(
        &conn,
        crate::features::jobs::store::FINISHED_JOB_COUNTS,
        &[&"team", &cutoff],
    );
    assert!(plan.contains("idx_jobs_team_finished"), "{plan}");
    let failed = crate::features::jobs::store::failed_jobs_sql();
    let plan = query_plan(&conn, &failed, &[&"team", &cutoff, &5_i64]);
    assert!(plan.contains("idx_jobs_team"), "{plan}");
    assert!(!plan.contains("SCAN jobs"), "{plan}");
    let plan = query_plan(
        &conn,
        crate::features::jobs::store::RECENT_LAUNCHED_TEMPLATES,
        &[&"team", &cutoff, &5_i64],
    );
    assert!(plan.contains("idx_jobs_team"), "{plan}");
    assert!(!plan.contains("SCAN jobs"), "{plan}");
    let plan = query_plan(&conn, crate::features::jobs::store::JOBS_BUSY, &[]);
    assert!(plan.contains("idx_jobs_status"), "{plan}");
    let plan = query_plan(
        &conn,
        crate::features::jobs::store::GLOBAL_RUNNING_JOBS,
        &[],
    );
    assert!(plan.contains("idx_jobs_status"), "{plan}");
    let running = crate::features::workflows::store::workflow_glance_running_sql();
    let plan = query_plan(&conn, &running, &[&"team", &5_i64]);
    assert!(plan.contains("idx_workflow_jobs_team_status"), "{plan}");
    let failed = crate::features::workflows::store::workflow_glance_failed_sql();
    let plan = query_plan(&conn, &failed, &[&"team", &cutoff, &5_i64]);
    assert!(plan.contains("idx_workflow_jobs_team_status"), "{plan}");

    drop(conn);
    let _ = std::fs::remove_dir_all(dir);
}

fn fill_jobs(conn: &mut rusqlite::Connection, from: i64, to: i64) {
    let tx = conn.transaction().expect("transaction");
    {
        let mut statement = tx
            .prepare(
                "INSERT INTO jobs (id, team_id, template_id, name, tool, status, extra_vars,
                    launched_by, trigger, started_at, finished_at, created_at)
                 VALUES (?1, 'team', ?2, ?3, ?4, ?5, '{}', 'admin', ?6, ?7, ?7, ?8)",
            )
            .expect("insert job");
        for index in from..to {
            let status =
                ["successful", "failed", "running", "pending", "canceled"][index as usize % 5];
            let stamp = crate::db::plus_secs(-index);
            let finished = (status != "running" && status != "pending").then(|| stamp.clone());
            statement
                .execute(rusqlite::params![
                    format!("job-{index:06}"),
                    format!("tpl-{}", index % 50),
                    format!("Deploy web {}", index % 500),
                    ["ansible", "shell", "tofu", "terraform"][index as usize % 4],
                    status,
                    ["manual", "schedule", "webhook"][index as usize % 3],
                    finished,
                    stamp
                ])
                .expect("job");
        }
    }
    tx.commit().expect("commit");
}

fn job_sql(query: &crate::db::JobQuery) -> crate::features::jobs::store::JobSql {
    crate::features::jobs::store::list_jobs_sql(crate::store::sql::Dialect::Sqlite, "team", query)
}

#[test]
fn the_job_list_filters_use_their_indexes_and_cap_the_count() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-job-list-plan-{nanos}"));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let mut conn = crate::db::open(&dir.join("koreograf.db")).expect("database");
    fill_jobs(&mut conn, 0, 20_000);
    conn.execute("ANALYZE", []).expect("analyze");

    let query = |field: &str, value: &str| {
        let mut query = crate::db::JobQuery::default();
        match field {
            "q" => query.q = value.into(),
            "status" => query.status = value.into(),
            "tool" => query.tool = value.into(),
            "trigger" => query.trigger = value.into(),
            _ => query.template_id = value.into(),
        }
        query
    };
    for (field, value, index) in [
        ("q", "web 4", "idx_jobs_team_search"),
        ("q", "zzz", "idx_jobs_team_search"),
        ("status", "failed", "idx_jobs_team_status"),
        ("tool", "shell", "idx_jobs_team_tool"),
        ("trigger", "schedule", "idx_jobs_team_trigger"),
        ("template_id", "tpl-7", "idx_jobs_team_template"),
    ] {
        let spec = job_sql(&query(field, value));
        let plan = query_plan(&conn, &spec.sql, &spec.sqlite_params());
        assert!(plan.contains(index), "{field}: {plan}");
        assert!(!plan.contains("SCAN jobs"), "{field}: {plan}");
    }

    let search = crate::features::jobs::store::search_job_ids_sql(
        crate::store::sql::Dialect::Sqlite,
        "team",
        &query("q", "zzz"),
    );
    let plan = query_plan(&conn, &search.sql, &search.sqlite_params());
    assert!(plan.contains("idx_jobs_team_search"), "{plan}");
    assert!(!plan.contains("SCAN jobs"), "{plan}");
    let (items, total) = crate::features::jobs::store::list_jobs(&conn, "team", &query("q", "zzz"))
        .expect("empty search");
    assert!(items.is_empty());
    assert_eq!(total, 0);

    fill_jobs(&mut conn, 20_000, 40_000);
    conn.execute("ANALYZE", []).expect("analyze");
    use crate::features::jobs::store as job_store;
    let (_, total) =
        job_store::list_jobs(&conn, "team", &crate::db::JobQuery::default()).expect("job page");
    assert_eq!(total, job_store::JOB_TOTAL_CAP + 1);
    assert_eq!(
        job_store::job_total(total),
        (job_store::JOB_TOTAL_CAP, true)
    );
    assert_eq!(job_store::job_total(9_999), (9_999, false));
    assert_eq!(
        job_store::job_total(job_store::JOB_TOTAL_CAP),
        (job_store::JOB_TOTAL_CAP, false)
    );
    let (items, total) =
        job_store::list_jobs(&conn, "team", &query("q", "Deploy web 4")).expect("search page");
    assert_eq!(items.len(), 25);
    assert!(total > 25);
    let deep = crate::db::JobQuery {
        limit: 25,
        offset: job_store::JOB_TOTAL_CAP,
        ..Default::default()
    };
    let (items, _) = job_store::list_jobs(&conn, "team", &deep).expect("deep page");
    assert!(items.is_empty());
    for offset in [job_store::JOB_TOTAL_CAP + 1, 20_000] {
        let far = crate::db::JobQuery {
            limit: 25,
            offset,
            ..Default::default()
        };
        let (items, _) = job_store::list_jobs(&conn, "team", &far).expect("far page");
        assert!(items.is_empty(), "offset {offset}");
    }
    let last = crate::db::JobQuery {
        limit: 25,
        offset: job_store::JOB_TOTAL_CAP - 10,
        ..Default::default()
    };
    let (items, _) = job_store::list_jobs(&conn, "team", &last).expect("last page");
    assert_eq!(items.len(), 10);
    let plan = query_plan(&conn, &search.sql, &search.sqlite_params());
    assert!(plan.contains("idx_jobs_team_search"), "{plan}");

    drop(conn);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_workflow_idle_limit_follows_the_job_timeout() {
    let interval = Duration::from_millis(400);
    assert_eq!(idle_limit(1_800, interval), 9_000);
    assert_eq!(idle_limit(60, interval), 300);
    assert_eq!(idle_limit(60, Duration::from_millis(10)), 12_000);
}

#[test]
fn maintenance_refuses_template_and_workflow_launches() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-maint-launch-{nanos}"));
    let state = crate::boot(config(&dir)).expect("boot");
    let team_id = team_of(&state);
    let (template_id, workflow_id) = {
        let db = state.db().expect("db");
        let template_id: String = db
            .query_row(
                "SELECT id FROM templates WHERE name = 'Healthcheck'",
                [],
                |row| row.get(0),
            )
            .expect("template");
        let workflow_id: String = db
            .query_row(
                "SELECT id FROM workflows WHERE name = 'Self-Heal Ablauf'",
                [],
                |row| row.get(0),
            )
            .expect("workflow");
        (template_id, workflow_id)
    };
    state.begin_maintenance().expect("maintenance");
    let launch_err = launch(
        &state,
        LaunchRequest {
            team_id: team_id.clone(),
            template_id,
            extra_vars: json!({}),
            launched_by: "admin".into(),
            trigger: "manual".into(),
            workflow_job_id: None,
            workflow_node_id: None,
            parameters_override: None,
            overrides: LaunchOverrides::default(),
        },
    )
    .expect_err("template launch");
    assert!(
        launch_err
            .to_string()
            .contains("maintenance_mode_is_active"),
        "{launch_err}"
    );
    let workflow_err =
        launch_workflow(&state, &team_id, &workflow_id, json!({}), "admin", "manual")
            .expect_err("workflow launch");
    assert!(
        workflow_err
            .to_string()
            .contains("maintenance_mode_is_active"),
        "{workflow_err}"
    );
    state.end_maintenance();
    let _ = std::fs::remove_dir_all(dir);
}

fn enter_maintenance(state: &Shared) {
    state.migration.lock().expect("migration").maintenance_since = Some(db::now());
}

fn leave_maintenance(state: &Shared) {
    state.migration.lock().expect("migration").maintenance_since = None;
}

fn conflict_or_bad_key(err: crate::error::ApiError) -> String {
    match err {
        crate::error::ApiError::BadRequest(message) => message.key,
        other => panic!("expected bad request, got {other:?}"),
    }
}

#[test]
fn a_workflow_launch_refuses_during_maintenance() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-wf-maint-{nanos}"));
    let state = crate::boot(config(&dir)).expect("boot");
    let team_id = team_of(&state);
    let workflow_id = {
        let db = state.db().expect("db");
        let template_id = insert_shell(&db, &team_id, None, "true");
        insert_override_workflow(&db, &team_id, &template_id, json!({}), false)
    };
    enter_maintenance(&state);
    let err = launch_workflow(&state, &team_id, &workflow_id, json!({}), "admin", "manual")
        .expect_err("maintenance");
    assert_eq!(conflict_or_bad_key(err), "maintenance_mode_is_active");
    {
        let db = state.db().expect("db");
        let count: i64 = db
            .query_row("SELECT COUNT(*) FROM workflow_jobs", [], |row| row.get(0))
            .expect("count");
        assert_eq!(count, 0);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_job_does_not_start_during_maintenance() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-queue-maint-{nanos}"));
    std::fs::create_dir_all(&dir).expect("dir");
    let mut cfg = config(&dir);
    cfg.max_concurrent_jobs = 1;
    cfg.max_concurrent_jobs_per_team = 1;
    let state = crate::boot(cfg).expect("boot");
    let team_id = team_of(&state);
    let release = dir.join("release");
    let started = dir.join("started");
    let template_id = {
        let db = state.db().expect("db");
        let script = format!(
            "touch '{}'\nwhile [ ! -f '{}' ]; do sleep 1; done\n",
            started.display(),
            release.display()
        );
        insert_shell(&db, &team_id, None, &script)
    };
    let first = launch(
        &state,
        LaunchRequest {
            team_id: team_id.clone(),
            template_id: template_id.clone(),
            extra_vars: json!({}),
            launched_by: "admin".into(),
            trigger: "manual".into(),
            workflow_job_id: None,
            workflow_node_id: None,
            parameters_override: None,
            overrides: LaunchOverrides::default(),
        },
    )
    .expect("first");
    for _ in 0..50 {
        if started.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(started.exists(), "the first job must start");
    let second = launch(
        &state,
        LaunchRequest {
            team_id,
            template_id,
            extra_vars: json!({}),
            launched_by: "admin".into(),
            trigger: "manual".into(),
            workflow_job_id: None,
            workflow_node_id: None,
            parameters_override: None,
            overrides: LaunchOverrides::default(),
        },
    )
    .expect("second");
    enter_maintenance(&state);
    std::fs::write(&release, "go").expect("release");
    for _ in 0..80 {
        let status = {
            let db = state.db().expect("db");
            crate::features::jobs::store::job(&db, &first)
                .expect("read")
                .expect("job")
                .status
        };
        if status != "pending" && status != "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    {
        let db = state.db().expect("db");
        let job = crate::features::jobs::store::job(&db, &second)
            .expect("read")
            .expect("job");
        assert_eq!(job.status, "pending", "queued job started in maintenance");
    }
    leave_maintenance(&state);
    for _ in 0..80 {
        let status = {
            let db = state.db().expect("db");
            crate::features::jobs::store::job(&db, &second)
                .expect("read")
                .expect("job")
                .status
        };
        if status != "pending" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    {
        let db = state.db().expect("db");
        let job = crate::features::jobs::store::job(&db, &second)
            .expect("read")
            .expect("job");
        assert_ne!(
            job.status, "pending",
            "queued job stayed pending after maintenance"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_job_starts_after_maintenance_longer_than_the_job_timeout() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-queue-timeout-{nanos}"));
    std::fs::create_dir_all(&dir).expect("dir");
    let mut cfg = config(&dir);
    cfg.max_concurrent_jobs = 1;
    cfg.max_concurrent_jobs_per_team = 1;
    cfg.job_timeout_secs = 1;
    let state = crate::boot(cfg).expect("boot");
    let team_id = team_of(&state);
    let release = dir.join("release");
    let started = dir.join("started");
    let template_id = {
        let db = state.db().expect("db");
        let script = format!(
            "touch '{}'\nwhile [ ! -f '{}' ]; do sleep 1; done\n",
            started.display(),
            release.display()
        );
        insert_shell(&db, &team_id, None, &script)
    };
    let first = launch(
        &state,
        LaunchRequest {
            team_id: team_id.clone(),
            template_id: template_id.clone(),
            extra_vars: json!({}),
            launched_by: "admin".into(),
            trigger: "manual".into(),
            workflow_job_id: None,
            workflow_node_id: None,
            parameters_override: None,
            overrides: LaunchOverrides::default(),
        },
    )
    .expect("first");
    for _ in 0..50 {
        if started.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(started.exists(), "the first job must start");
    let second = launch(
        &state,
        LaunchRequest {
            team_id,
            template_id,
            extra_vars: json!({}),
            launched_by: "admin".into(),
            trigger: "manual".into(),
            workflow_job_id: None,
            workflow_node_id: None,
            parameters_override: None,
            overrides: LaunchOverrides::default(),
        },
    )
    .expect("second");
    enter_maintenance(&state);
    std::fs::write(&release, "go").expect("release");
    for _ in 0..80 {
        let status = {
            let db = state.db().expect("db");
            crate::features::jobs::store::job(&db, &first)
                .expect("read")
                .expect("job")
                .status
        };
        if status != "pending" && status != "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    {
        let db = state.db().expect("db");
        let job = crate::features::jobs::store::job(&db, &second)
            .expect("read")
            .expect("job");
        assert_eq!(
            job.status, "pending",
            "queued job left pending after the job timeout"
        );
    }
    leave_maintenance(&state);
    for _ in 0..80 {
        let status = {
            let db = state.db().expect("db");
            crate::features::jobs::store::job(&db, &second)
                .expect("read")
                .expect("job")
                .status
        };
        if status != "pending" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    {
        let db = state.db().expect("db");
        let job = crate::features::jobs::store::job(&db, &second)
            .expect("read")
            .expect("job");
        assert_ne!(
            job.status, "pending",
            "queued job stayed pending after maintenance"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}
