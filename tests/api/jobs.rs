use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use koreograf::LocalJobs;
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::common::call_cookie as call;

use crate::common::*;

async fn insert_structured_events(harness: &TestApp, job_id: &str, lines: &[&str]) {
    if let Some(url) = harness.database_url.as_deref() {
        let client = postgres_client(url).await;
        for (index, line) in lines.iter().enumerate() {
            client
                .execute(
                    "INSERT INTO job_events (job_id, ts, stream, line)
                     VALUES ($1, $2, 'ansible', $3)",
                    &[&job_id, &format!("2026-01-01T00:00:0{index}Z"), line],
                )
                .await
                .expect("postgres structured event");
        }
    } else {
        let db = harness.state.db().expect("sqlite database");
        for (index, line) in lines.iter().enumerate() {
            db.execute(
                "INSERT INTO job_events (job_id, ts, stream, line)
                 VALUES (?1, ?2, 'ansible', ?3)",
                rusqlite::params![job_id, format!("2026-01-01T00:00:0{index}Z"), line],
            )
            .expect("sqlite structured event");
        }
    }
}

fn seed_ansible_job_sql(team: &str, id: &str) -> String {
    format!(
        "INSERT INTO jobs (
            id, team_id, name, tool, status, extra_vars, launched_by, trigger,
            started_at, finished_at, created_at, failed_hosts
         ) VALUES (
            '{id}', '{team}', 'Host detail', 'ansible', 'failed', '{{}}', 'admin',
            'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:01:00Z',
            '2026-01-01T00:00:00Z', '[]'
         )"
    )
}

async fn seed_viewer(app: &axum::Router, admin: &str, team: &str, username: &str) -> String {
    let (status, created, _) = call(
        app,
        "POST",
        "/api/users",
        Some(admin),
        Some(team),
        Some(json!({
            "username": username,
            "display_name": username,
            "password": format!("{username}-pass"),
            "is_admin": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (status, member, _) = call(
        app,
        "POST",
        &format!("/api/teams/{team}/members"),
        Some(admin),
        Some(team),
        Some(json!({"username": username, "role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{member}");
    let (status, _, cookie) = call(
        app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": username, "password": format!("{username}-pass")})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    cookie.expect("viewer cookie")
}

#[allow(clippy::too_many_arguments)]
async fn seed_finished_job(
    harness: &TestApp,
    id: &str,
    team: &str,
    template_id: Option<&str>,
    tool: &str,
    status: &str,
    parameters: &Value,
    failed_hosts: &Value,
) {
    let template = template_id
        .map(|item| format!("'{item}'"))
        .unwrap_or_else(|| "NULL".into());
    let extra = parameters
        .get("extra_vars")
        .cloned()
        .unwrap_or_else(|| json!({}))
        .to_string()
        .replace('\'', "''");
    let parameters = parameters.to_string().replace('\'', "''");
    let failed = failed_hosts.to_string().replace('\'', "''");
    let finished = if matches!(status, "successful" | "failed" | "canceled") {
        "'2026-01-01T00:01:00Z'"
    } else {
        "NULL"
    };
    harness
        .execute_sql(&format!(
            "INSERT INTO jobs (
                id, team_id, template_id, name, tool, status, extra_vars, launched_by,
                trigger, started_at, finished_at, created_at, parameters, failed_hosts
             ) VALUES (
                '{id}', '{team}', {template}, 'Seed', '{tool}', '{status}', '{extra}',
                'admin', 'manual', '2026-01-01T00:00:00Z', {finished},
                '2026-01-01T00:00:00Z', '{parameters}', '{failed}'
             )"
        ))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn viewers_see_secret_extra_vars_redacted_and_operators_keep_them() {
    let harness = TestApp::boot("extra-var-redaction", Options::default());
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;
    let extra = json!({
        "db_password": "hunter2",
        "API_TOKEN": "token-value",
        "client_secret": "secret-value",
        "plain": "visible",
        "nested": {"db_password": "nested-secret-value", "keep": "nested-value"},
        "items": [{"secret": "list-secret-value"}]
    });

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/v1/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Secret vars",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"},
            "extra_vars": extra,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();

    let viewer = seed_viewer(&app, &cookie, &team, "vars-viewer").await;
    let (status, _, _) = call(
        &app,
        "POST",
        "/api/users",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "username": "vars-operator",
            "display_name": "Vars operator",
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
        Some(json!({"username": "vars-operator", "role": "operator"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, _, operator) = call(
        &app,
        "POST",
        "/api/v1/login",
        None,
        None,
        Some(json!({"username": "vars-operator", "password": "operator-pass"})),
    )
    .await;
    let operator = operator.expect("operator cookie");

    let (status, viewer_template, _) = call(
        &app,
        "GET",
        &format!("/api/v1/templates/{template_id}"),
        Some(&viewer),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer_template}");
    let viewer_vars = &viewer_template["extra_vars"];
    assert_eq!(viewer_vars["db_password"], "[redacted]");
    assert_eq!(viewer_vars["API_TOKEN"], "[redacted]");
    assert_eq!(viewer_vars["client_secret"], "[redacted]");
    assert_eq!(viewer_vars["plain"], "visible");
    assert_eq!(viewer_vars["nested"]["db_password"], "[redacted]");
    assert_eq!(viewer_vars["nested"]["keep"], "nested-value");
    assert_eq!(viewer_vars["items"][0]["secret"], "[redacted]");
    let viewer_text = viewer_template.to_string();
    assert!(!viewer_text.contains("hunter2"), "{viewer_text}");
    assert!(!viewer_text.contains("token-value"), "{viewer_text}");
    assert!(
        !viewer_text.contains("nested-secret-value"),
        "{viewer_text}"
    );
    assert!(!viewer_text.contains("list-secret-value"), "{viewer_text}");

    let (status, operator_template, _) = call(
        &app,
        "GET",
        &format!("/api/v1/templates/{template_id}"),
        Some(&operator),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{operator_template}");
    assert_eq!(operator_template["extra_vars"]["db_password"], "hunter2");
    assert_eq!(operator_template["extra_vars"]["API_TOKEN"], "token-value");
    assert_eq!(
        operator_template["extra_vars"]["nested"]["db_password"],
        "nested-secret-value"
    );

    let (status, templates, _) = call(
        &app,
        "GET",
        "/api/v1/templates",
        Some(&viewer),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{templates}");
    let listed = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == template_id)
        .unwrap();
    assert_eq!(listed["extra_vars"]["db_password"], "[redacted]");
    assert_eq!(listed["extra_vars"]["plain"], "visible");

    let parameters = json!({"tool": "shell", "extra_vars": extra});
    seed_finished_job(
        &harness,
        "vars-job",
        &team,
        Some(&template_id),
        "shell",
        "successful",
        &parameters,
        &json!([]),
    )
    .await;

    let (status, viewer_job, _) = call(
        &app,
        "GET",
        "/api/v1/jobs/vars-job",
        Some(&viewer),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer_job}");
    assert_eq!(viewer_job["extra_vars"]["db_password"], "[redacted]");
    assert_eq!(viewer_job["extra_vars"]["plain"], "visible");
    assert_eq!(
        viewer_job["parameters"]["extra_vars"]["API_TOKEN"],
        "[redacted]"
    );
    assert_eq!(
        viewer_job["parameters"]["extra_vars"]["nested"]["db_password"],
        "[redacted]"
    );
    assert_eq!(
        viewer_job["parameters"]["extra_vars"]["nested"]["keep"],
        "nested-value"
    );
    let viewer_job_text = viewer_job.to_string();
    assert!(!viewer_job_text.contains("hunter2"), "{viewer_job_text}");
    assert!(
        !viewer_job_text.contains("token-value"),
        "{viewer_job_text}"
    );

    let (status, operator_job, _) = call(
        &app,
        "GET",
        "/api/v1/jobs/vars-job",
        Some(&operator),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{operator_job}");
    assert_eq!(operator_job["extra_vars"]["db_password"], "hunter2");
    assert_eq!(
        operator_job["parameters"]["extra_vars"]["API_TOKEN"],
        "token-value"
    );

    let (status, jobs, _) = call(
        &app,
        "GET",
        "/api/v1/jobs",
        Some(&viewer),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{jobs}");
    let job = jobs["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "vars-job")
        .unwrap();
    assert_eq!(job["extra_vars"]["db_password"], "[redacted]");
    assert_eq!(job["extra_vars"]["plain"], "visible");

    let (status, viewer_overview, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&viewer),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer_overview}");
    let overview_job = viewer_overview["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "vars-job")
        .expect("job in overview");
    assert_eq!(overview_job["extra_vars"]["db_password"], "[redacted]");
    assert_eq!(overview_job["extra_vars"]["plain"], "visible");
    assert_eq!(
        overview_job["parameters"]["extra_vars"]["db_password"],
        "[redacted]"
    );
    assert_eq!(overview_job["parameters"]["extra_vars"]["plain"], "visible");
    let viewer_overview_text = viewer_overview.to_string();
    assert!(
        !viewer_overview_text.contains("hunter2"),
        "{viewer_overview_text}"
    );

    let (status, operator_overview, _) = call(
        &app,
        "GET",
        "/api/v1/overview",
        Some(&operator),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{operator_overview}");
    let overview_job = operator_overview["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "vars-job")
        .expect("job in overview");
    assert_eq!(overview_job["extra_vars"]["db_password"], "hunter2");
    assert_eq!(
        overview_job["parameters"]["extra_vars"]["db_password"],
        "hunter2"
    );

    let workflow_graph = json!({
        "nodes": [{
            "id": "one",
            "template_id": template_id,
            "name": "Secret node",
            "overrides": {
                "extra_vars": {"db_password": "node-hunter2", "plain": "node-visible"}
            }
        }],
        "edges": []
    });
    let (status, workflow, _) = call(
        &app,
        "POST",
        "/api/v1/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Secret workflow",
            "description": "",
            "graph": workflow_graph,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    let workflow_id = workflow["id"].as_str().unwrap().to_string();

    harness
        .execute_sql(&format!(
            "INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at
             ) VALUES (
                'vars-run', '{workflow_id}', '{team}', 'Secret run', 'pending',
                '{{\"db_password\":\"run-hunter2\",\"plain\":\"run-visible\"}}',
                'admin', 'manual', '2026-01-01T00:00:00Z', NULL
             )"
        ))
        .await;

    let workflow_node = |value: &Value| {
        value["graph"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["id"] == "one")
            .cloned()
            .expect("workflow node")
    };

    let (status, viewer_workflow, _) = call(
        &app,
        "GET",
        &format!("/api/v1/workflows/{workflow_id}"),
        Some(&viewer),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer_workflow}");
    let node = workflow_node(&viewer_workflow);
    assert_eq!(node["overrides"]["extra_vars"]["db_password"], "[redacted]");
    assert_eq!(node["overrides"]["extra_vars"]["plain"], "node-visible");
    assert!(!viewer_workflow.to_string().contains("node-hunter2"));

    let (status, operator_workflow, _) = call(
        &app,
        "GET",
        &format!("/api/v1/workflows/{workflow_id}"),
        Some(&operator),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{operator_workflow}");
    let node = workflow_node(&operator_workflow);
    assert_eq!(
        node["overrides"]["extra_vars"]["db_password"],
        "node-hunter2"
    );

    let (status, viewer_run, _) = call(
        &app,
        "GET",
        "/api/v1/workflow-jobs/vars-run",
        Some(&viewer),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer_run}");
    assert_eq!(viewer_run["extra_vars"]["db_password"], "[redacted]");
    assert_eq!(viewer_run["extra_vars"]["plain"], "run-visible");
    let node = workflow_node(&viewer_run);
    assert_eq!(node["overrides"]["extra_vars"]["db_password"], "[redacted]");
    assert!(!viewer_run.to_string().contains("run-hunter2"));

    let (status, operator_run, _) = call(
        &app,
        "GET",
        "/api/v1/workflow-jobs/vars-run",
        Some(&operator),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{operator_run}");
    assert_eq!(operator_run["extra_vars"]["db_password"], "run-hunter2");
    let node = workflow_node(&operator_run);
    assert_eq!(
        node["overrides"]["extra_vars"]["db_password"],
        "node-hunter2"
    );

    let (status, hook, _) = call(
        &app,
        "POST",
        "/api/v1/hooks",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Secret hook",
            "match_alertname": "SecretAlert",
            "template_id": template_id,
            "extra_vars": {"db_password": "hook-hunter2", "plain": "hook-visible"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{hook}");

    let hook_extra = |value: &Value| {
        value
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == "Secret hook")
            .cloned()
            .expect("hook in list")
    };

    let (status, viewer_hooks, _) = call(
        &app,
        "GET",
        "/api/v1/hooks",
        Some(&viewer),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer_hooks}");
    let listed = hook_extra(&viewer_hooks);
    assert_eq!(listed["extra_vars"]["db_password"], "[redacted]");
    assert_eq!(listed["extra_vars"]["plain"], "hook-visible");
    assert!(!viewer_hooks.to_string().contains("hook-hunter2"));

    let (status, operator_hooks, _) = call(
        &app,
        "GET",
        "/api/v1/hooks",
        Some(&operator),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{operator_hooks}");
    let listed = hook_extra(&operator_hooks);
    assert_eq!(listed["extra_vars"]["db_password"], "hook-hunter2");
}

#[tokio::test(flavor = "multi_thread")]
async fn host_ansible_detail_is_bounded_censored_and_past_the_cap() {
    let harness = TestApp::boot("host-detail", Options::default());
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;
    let id = "host-detail-job";
    harness.execute_sql(&seed_ansible_job_sql(&team, id)).await;
    let work = harness.dir.join("jobs").join(id);
    std::fs::create_dir_all(&work).expect("work dir");
    let mut sidecar = String::from(
        r#"{"type":"play_start","play":"Bulk demo","index":1}
{"type":"task_start","play":"Bulk demo","play_index":1,"index":1,"task":"Ping","role":"bulk"}
"#,
    );
    for index in 1..=2100 {
        sidecar.push_str(&format!(
            "{{\"type\":\"host_result\",\"play\":\"Bulk demo\",\"play_index\":1,\"index\":1,\"task\":\"Ping\",\"role\":\"bulk\",\"host\":\"bulk-{index:04}\",\"status\":\"ok\",\"msg\":\"result {index}\"}}\n"
        ));
    }
    for index in 0..600 {
        sidecar.push_str(&format!(
            "{{\"type\":\"host_result\",\"play\":\"Bulk demo\",\"play_index\":1,\"index\":1,\"task\":\"Ping\",\"role\":\"bulk\",\"host\":\"busy\",\"status\":\"ok\",\"msg\":\"busy {index}\"}}\n"
        ));
    }
    sidecar.push_str(
        r#"{"type":"host_result","play":"Bulk demo","play_index":1,"index":1,"task":"Ping","role":"bulk","host":"secret-host","status":"failed","msg":"password=hunter2","stdout":"hunter2","stderr":"hunter2","diff":"hunter2","censored":true}
"#,
    );
    sidecar.push_str(&format!(
        "{{\"type\":\"host_result\",\"play\":\"Bulk demo\",\"play_index\":1,\"index\":1,\"task\":\"Ping\",\"role\":\"bulk\",\"host\":\"path-host\",\"status\":\"ok\",\"msg\":\"written to {}/project/report\"}}\n",
        work.display()
    ));
    std::fs::write(work.join("ansible-events.jsonl"), sidecar).expect("sidecar");

    let detail = |host: &str| {
        let app = app.clone();
        let cookie = cookie.clone();
        let team = team.clone();
        let id = id.to_string();
        let host = host.to_string();
        async move {
            call(
                &app,
                "GET",
                &format!("/api/v1/jobs/{id}/ansible?host={host}"),
                Some(&cookie),
                Some(&team),
                None,
            )
            .await
        }
    };

    let (status, page, _) = detail("bulk-2100").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["host"], "bulk-2100");
    assert_eq!(page["truncated"], false, "{page}");
    assert_eq!(page["reason"], Value::Null, "{page}");
    let events = page["events"].as_array().expect("events");
    assert!(!events.is_empty(), "{page}");
    assert_eq!(events[0]["type"], "task_start", "{page}");
    assert_eq!(events[0]["task"], "Ping");
    let results = events
        .iter()
        .filter(|event| event["type"] == "host_result")
        .collect::<Vec<_>>();
    assert_eq!(results.len(), 1, "{page}");
    assert_eq!(results[0]["host"], "bulk-2100");
    assert_eq!(results[0]["msg"], "result 2100");
    assert!(!page.to_string().contains("bulk-0001"), "{page}");

    let (status, busy, _) = detail("busy").await;
    assert_eq!(status, StatusCode::OK, "{busy}");
    assert_eq!(busy["truncated"], true, "{busy}");
    let events = busy["events"].as_array().expect("events");
    assert!(events.len() <= 500, "{busy}");
    assert_eq!(events.len(), 500, "{busy}");
    assert!(events
        .iter()
        .filter(|event| event["type"] == "host_result")
        .all(|event| event["host"] == "busy"));

    let (status, secret, _) = detail("secret-host").await;
    assert_eq!(status, StatusCode::OK, "{secret}");
    assert!(!secret.to_string().contains("hunter2"), "{secret}");
    let events = secret["events"].as_array().expect("events");
    let result = events
        .iter()
        .find(|event| event["type"] == "host_result")
        .expect("result");
    assert_eq!(result["censored"], true);
    assert!(result.get("msg").is_none(), "{secret}");

    let (status, path, _) = detail("path-host").await;
    assert_eq!(status, StatusCode::OK, "{path}");
    assert!(path.to_string().contains("[work]/project/report"), "{path}");
    assert!(
        !path.to_string().contains(&work.display().to_string()),
        "{path}"
    );

    let (status, unknown, _) = detail("missing-host").await;
    assert_eq!(status, StatusCode::OK, "{unknown}");
    assert_eq!(unknown["events"], json!([]));
    assert_eq!(unknown["reason"], "host_not_in_ansible_events");

    harness
        .execute_sql(&seed_ansible_job_sql(&team, "no-sidecar"))
        .await;
    let (status, missing, _) = call(
        &app,
        "GET",
        "/api/v1/jobs/no-sidecar/ansible?host=web-1",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{missing}");
    assert_eq!(missing["events"], json!([]));
    assert_eq!(missing["reason"], "ansible_events_unavailable");

    let (status, missing_host, _) = call(
        &app,
        "GET",
        &format!("/api/v1/jobs/{id}/ansible"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{missing_host}");
    assert_eq!(missing_host["error"], "invalid_query_parameter");

    let (status, bad_id, _) = call(
        &app,
        "GET",
        "/api/v1/jobs/%2E%2E/ansible?host=web-1",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{bad_id}");
    assert_eq!(bad_id["error"], "not_found");

    let viewer = seed_viewer(&app, &cookie, &team, "host-viewer").await;
    let (status, allowed, _) = call(
        &app,
        "GET",
        &format!("/api/v1/jobs/{id}/ansible?host=bulk-2100"),
        Some(&viewer),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{allowed}");
    assert_eq!(allowed["events"][1]["host"], "bulk-2100");

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        harness
            .execute_sql(&seed_ansible_job_sql(&team, "symlink-job"))
            .await;
        let link_work = harness.dir.join("jobs").join("symlink-job");
        std::fs::create_dir_all(&link_work).expect("symlink work dir");
        let outside = harness.dir.join("outside-events.jsonl");
        std::fs::write(
            &outside,
            "{\"type\":\"host_result\",\"play\":\"Site\",\"play_index\":1,\"index\":1,\"task\":\"Ping\",\"host\":\"web-1\",\"status\":\"ok\",\"msg\":\"outside\"}\n",
        )
        .expect("outside file");
        symlink(&outside, link_work.join("ansible-events.jsonl")).expect("sidecar symlink");
        let (status, linked, _) = call(
            &app,
            "GET",
            "/api/v1/jobs/symlink-job/ansible?host=web-1",
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{linked}");
        assert_eq!(linked["events"], json!([]), "{linked}");
        assert_eq!(linked["reason"], "ansible_events_unavailable", "{linked}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn job_events_stream_reaches_the_end_event() {
    let harness = TestApp::boot("events-end", Options::default());
    let app = harness.app.clone();
    let (cookie, team) = sign_in(&app).await;
    let parameters = json!({"tool": "shell", "extra_vars": {}});
    seed_finished_job(
        &harness,
        "sse-job",
        &team,
        None,
        "shell",
        "successful",
        &parameters,
        &json!([]),
    )
    .await;
    harness
        .execute_sql(
            "INSERT INTO job_events (job_id, ts, stream, line)
             VALUES ('sse-job', '2026-01-01T00:00:01Z', 'stdout', 'sse-line')",
        )
        .await;

    let (status, stream, _) = call(
        &app,
        "GET",
        "/api/v1/jobs/sse-job/events?after=0",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stream}");
    let stream = stream.as_str().expect("event stream");
    let names = stream
        .lines()
        .filter_map(|line| line.strip_prefix("event: "))
        .collect::<Vec<_>>();
    assert_eq!(names.first(), Some(&"log"), "{stream}");
    assert_eq!(names.last(), Some(&"end"), "{stream}");
    let data = stream
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|line| serde_json::from_str::<Value>(line).expect("event data"))
        .collect::<Vec<_>>();
    assert_eq!(
        data.last(),
        Some(&json!({"status": "successful", "finished_at": "2026-01-01T00:01:00Z"})),
        "{stream}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn structured_ansible_events_stay_out_of_the_raw_log() {
    let harness = TestApp::boot("structured", Options::default());
    let app = harness.app.clone();
    let (cookie, team) = sign_in(&app).await;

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
    let health = templates
        .as_array()
        .expect("templates")
        .iter()
        .find(|item| item["name"] == "Healthcheck")
        .expect("healthcheck");
    let template_id = health["id"].as_str().expect("template id");
    let (status, launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");
    let job_id = launched["id"].as_str().expect("job id").to_string();

    let mut job = Value::Null;
    for _ in 0..80 {
        let (status, current, _) = call(
            &app,
            "GET",
            &format!("/api/jobs/{job_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{current}");
        job = current;
        if matches!(
            job["status"].as_str(),
            Some("successful" | "failed" | "canceled")
        ) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        matches!(
            job["status"].as_str(),
            Some("successful" | "failed" | "canceled")
        ),
        "{job}"
    );
    assert_eq!(job["ansible_events"], json!([]), "{job}");
    let events = job["events"].as_array().expect("events");
    assert!(events
        .iter()
        .all(|event| event["stream"].as_str() != Some("ansible")));

    insert_structured_events(
        &harness,
        &job_id,
        &[
            r#"{"type":"play_start","play":"Site","index":1}"#,
            r#"{"type":"host_result","play":"Site","play_index":1,"index":1,"task":"Deploy","host":"web-1","status":"failed","msg":"boom"}"#,
        ],
    )
    .await;

    let (status, job, _) = call(
        &app,
        "GET",
        &format!("/api/jobs/{job_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    let structured = job["ansible_events"].as_array().expect("ansible_events");
    assert_eq!(structured.len(), 2, "{job}");
    assert_eq!(structured[0]["event"]["type"], "play_start");
    assert_eq!(structured[1]["event"]["status"], "failed");
    let events = job["events"].as_array().expect("events");
    assert!(!events.is_empty());
    assert!(events
        .iter()
        .all(|event| event["stream"].as_str() != Some("ansible")));

    let (status, output, _) = call(
        &app,
        "GET",
        &format!("/api/jobs/{job_id}/output"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let output = output.as_str().unwrap_or("");
    assert!(output.contains("healthcheck ok"), "{output}");
    assert!(!output.contains("play_start"), "{output}");
    assert!(!output.contains("host_result"), "{output}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_job_log_marks_a_fatal_line_and_keeps_galaxy_as_a_warning() {
    let harness = TestApp::boot("log-style", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

    let (status, _, _) = call(&app, "GET", "/js/main.js", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn login_shell_job_and_webhook() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let state = koreograf::boot(config(&dir, &Options::default())).unwrap();
    let app = koreograf::router(state);

    let (status, index, _) = call(&app, "GET", "/", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(index.as_str().unwrap_or("").contains("/js/main.js"));
    let (status, icon, _) = call(&app, "GET", "/favicon.svg", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(icon.as_str().unwrap_or("").contains("<svg"));
    let (status, metrics, _) =
        call_raw_peer(&app, "GET", "/metrics", loopback_peer(), None, &[], None).await;
    assert_eq!(status, StatusCode::OK);
    let metrics = String::from_utf8_lossy(&metrics);
    assert!(
        metrics.contains("# TYPE koreograf_jobs_started_total counter"),
        "{metrics}"
    );
    assert!(
        metrics.contains("# TYPE koreograf_cache_collections gauge"),
        "{metrics}"
    );
    assert!(!metrics.contains("test-admin-pass"));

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
    let health = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "Healthcheck")
        .unwrap();
    let health_id = health["id"].as_str().unwrap();

    let (status, job, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{health_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{job}");
    let job_id = job["id"].as_str().unwrap().to_string();

    let mut final_job = Value::Null;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let (status, body, _) = call(
            &app,
            "GET",
            &format!("/api/jobs/{job_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        if matches!(
            body["status"].as_str(),
            Some("successful" | "failed" | "canceled")
        ) {
            final_job = body;
            break;
        }
    }
    assert_eq!(
        final_job["status"], "successful",
        "log: {}",
        final_job["events"]
    );

    let mut metrics = String::new();
    for _ in 0..20 {
        let (status, body, _) =
            call_raw_peer(&app, "GET", "/metrics", loopback_peer(), None, &[], None).await;
        assert_eq!(status, StatusCode::OK);
        metrics = String::from_utf8_lossy(&body).to_string();
        if metrics.contains(
            "koreograf_jobs_finished_total{tool=\"shell\",playbook=\"health.sh\",status=\"successful\"} 1",
        ) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        metrics.contains("koreograf_jobs_started_total{tool=\"shell\",playbook=\"health.sh\"} 1"),
        "{metrics}"
    );
    assert!(
        metrics.contains(
            "koreograf_jobs_finished_total{tool=\"shell\",playbook=\"health.sh\",status=\"successful\"} 1"
        ),
        "{metrics}"
    );
    assert!(metrics.contains("team=\"Plattform\""), "{metrics}");
    assert!(
        metrics.contains("koreograf_cache_collections{"),
        "{metrics}"
    );
    assert!(metrics.contains("koreograf_cache_roles{"), "{metrics}");
    assert!(!metrics.contains("test-admin-pass"), "{metrics}");

    let (status, hooks, _) =
        call(&app, "GET", "/api/hooks", Some(&cookie), Some(&team), None).await;
    assert_eq!(status, StatusCode::OK, "{hooks}");
    let hook = &hooks.as_array().unwrap()[0];
    let hook_id = hook["id"].as_str().unwrap();
    let token = hook["token"].as_str().unwrap();

    let (status, ignored, _) = call(
        &app,
        "POST",
        &format!("/hooks/{hook_id}/{token}"),
        None,
        None,
        Some(json!({"alertname": "Other", "status": "firing"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ignored}");
    assert_eq!(ignored["status"], "ignored");

    let (status, accepted, _) = call(
        &app,
        "POST",
        &format!("/hooks/{hook_id}/{token}"),
        None,
        None,
        Some(json!({
            "status": "firing",
            "alerts": [{
                "status": "firing",
                "labels": {"alertname": "DiskSpaceLow", "instance": "web-1"}
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["status"], "accepted");
    assert!(accepted["workflow_job_id"].is_string());

    let (status, denied, _) = call(
        &app,
        "POST",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Zyklus",
            "graph": {
                "nodes": [
                    {"id": "a", "template_id": health_id, "name": "A", "x": 0, "y": 0},
                    {"id": "b", "template_id": health_id, "name": "B", "x": 10, "y": 10}
                ],
                "edges": [
                    {"from": "a", "to": "b", "when": "success"},
                    {"from": "b", "to": "a", "when": "success"}
                ]
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{denied}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// The launch handler used to lock the database and then lock it again while
/// building the response. `std::sync::Mutex` waits forever in that case, and
/// every later request stops. A timeout on another thread is the failure signal.

#[tokio::test(flavor = "multi_thread")]
async fn failed_job_shows_parameters_and_can_be_relaunched() {
    let harness = TestApp::boot("relaunch", Options::default());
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

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Kaputt",
            "tool": "shell",
            "entrypoint": "",
            "extra_vars": {"keep": "template"},
            "spec": {"script": "echo nope; exit 1"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap();

    let (status, blocked, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {"from_launch": "yes"}})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{blocked}");
    assert_eq!(blocked["error"], "prompt_on_launch_is_off");

    let (status, launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "extra_vars": {"from_launch": "yes"},
            "launch_with_options": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");
    let job_id = launched["id"].as_str().unwrap().to_string();

    let mut failed = Value::Null;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let (status, body, _) = call(
            &app,
            "GET",
            &format!("/api/jobs/{job_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if body["status"] == "failed" {
            failed = body;
            break;
        }
    }
    assert_eq!(failed["status"], "failed", "{failed}");
    let output_request = Request::builder()
        .method("GET")
        .uri(format!("/api/jobs/{job_id}/output"))
        .header("cookie", &cookie)
        .header("x-team-id", &team)
        .body(Body::empty())
        .unwrap();
    let output = app.clone().oneshot(output_request).await.unwrap();
    assert_eq!(output.status(), StatusCode::OK);
    let disposition = output
        .headers()
        .get("content-disposition")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    assert!(disposition.contains("attachment"));
    assert!(disposition.contains("filename=\"kaputt-"));
    let output_body = output.into_body().collect().await.unwrap().to_bytes();
    let output_text = String::from_utf8_lossy(&output_body);
    assert!(output_text.contains("nope"), "{output_text}");
    assert_eq!(failed["parameters"]["tool"], "shell");
    assert_eq!(failed["parameters"]["extra_vars"]["keep"], "template");
    assert_eq!(failed["parameters"]["extra_vars"]["from_launch"], "yes");
    assert!(failed["parameters"]["spec"]["script"]
        .as_str()
        .unwrap_or("")
        .contains("exit 1"));
    assert!(failed["failed_hosts"].as_array().unwrap().is_empty());

    let (status, copy, _) = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/relaunch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{copy}");
    assert_ne!(copy["id"], failed["id"]);
    assert_eq!(copy["trigger"], "relaunch");
    assert_eq!(copy["parameters"]["extra_vars"]["keep"], "template");
    assert_eq!(copy["parameters"]["extra_vars"]["from_launch"], "yes");

    let (status, denied, _) = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/relaunch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"only_failed_hosts": true})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{denied}");
    assert_eq!(denied["error"], "only_ansible_jobs_have_failed_hosts");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_successful_job_reuses_its_stored_parameters_and_links_the_source() {
    let harness = TestApp::boot("successful-relaunch", Options::default());
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Green",
            "tool": "shell",
            "entrypoint": "",
            "extra_vars": {"keep": "template"},
            "spec": {"script": "true"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();
    let (status, single, _) = call(
        &app,
        "GET",
        &format!("/api/v1/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{single}");
    assert_eq!(single["id"], template_id);
    assert_eq!(single["tool"], "shell");
    let (status, inventory, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Kept hosts", "body": "[web]\nweb-1\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{inventory}");
    let inventory_id = inventory["id"].as_str().unwrap().to_string();
    let (status, credential, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Kept SSH",
            "kind": "ssh",
            "secret": {"username": "deploy", "password": "kept-pass"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{credential}");
    let credential_id = credential["id"].as_str().unwrap().to_string();

    let parameters = json!({
        "template_id": template_id,
        "template_name": "Green",
        "tool": "shell",
        "entrypoint": "",
        "inventory_id": inventory_id,
        "inventory_name": "Kept hosts",
        "credential_id": credential_id,
        "credential_name": "Kept SSH",
        "credential_kind": "ssh",
        "credentials": [{"id": credential_id, "name": "Kept SSH", "kind": "ssh"}],
        "extra_vars": {"keep": "template", "from_launch": "yes"},
        "spec": {"script": "true"},
        "project_commit": "1234567",
        "project_commit_full": "1234567890abcdef1234567890abcdef12345678"
    });
    seed_finished_job(
        &harness,
        "successful-source",
        &team,
        Some(&template_id),
        "shell",
        "successful",
        &parameters,
        &json!([]),
    )
    .await;
    harness
        .execute_sql(
            "UPDATE jobs SET extra_vars = '{\"from_launch\":\"yes\"}' \
             WHERE id = 'successful-source'",
        )
        .await;

    let (status, copy, _) = call(
        &app,
        "POST",
        "/api/jobs/successful-source/relaunch",
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{copy}");
    assert_ne!(copy["id"], "successful-source");
    assert_eq!(copy["trigger"], "relaunch");
    assert_eq!(copy["parameters"]["source_job_id"], "successful-source");
    assert_eq!(copy["parameters"]["inventory_id"], inventory_id);
    assert_eq!(copy["parameters"]["credentials"][0]["id"], credential_id);
    assert_eq!(copy["parameters"]["spec"]["script"], "true");
    assert_eq!(copy["parameters"]["extra_vars"]["keep"], "template");
    assert_eq!(copy["parameters"]["extra_vars"]["from_launch"], "yes");
    assert_eq!(copy["extra_vars"], json!({"from_launch": "yes"}));
    assert!(copy["parameters"].get("project_commit").is_none());
    assert!(
        !copy.to_string().contains("kept-pass"),
        "relaunch echoed a credential secret"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn relaunch_with_changes_only_accepts_prompted_fields() {
    let harness = TestApp::boot("relaunch-changes", Options::default());
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;

    let (status, inventory, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Prompt hosts", "body": "[web]\nweb-1\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{inventory}");
    let inventory_id = inventory["id"].as_str().unwrap().to_string();
    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Partial",
            "tool": "ansible",
            "entrypoint": "site.yml",
            "inventory_id": inventory_id,
            "no_environment": true,
            "prompt_fields": ["limit"],
            "extra_vars": {"keep": "template"},
            "spec": {"job_type": "run", "tags": "ping", "limit": "web"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();
    let parameters = json!({
        "template_id": template_id,
        "template_name": "Partial",
        "tool": "ansible",
        "entrypoint": "site.yml",
        "inventory_id": inventory_id,
        "inventory_name": "Prompt hosts",
        "extra_vars": {"keep": "template", "stored": "yes"},
        "spec": {"job_type": "run", "tags": "ping", "limit": "web"}
    });
    seed_finished_job(
        &harness,
        "prompt-source",
        &team,
        Some(&template_id),
        "ansible",
        "successful",
        &parameters,
        &json!([]),
    )
    .await;

    let (status, copy, _) = call(
        &app,
        "POST",
        "/api/jobs/prompt-source/relaunch",
        Some(&cookie),
        Some(&team),
        Some(json!({"spec": {"limit": "db"}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{copy}");
    assert_eq!(copy["parameters"]["spec"]["limit"], "db");
    assert_eq!(copy["parameters"]["spec"]["tags"], "ping");
    assert_eq!(copy["parameters"]["spec"]["job_type"], "run");
    assert_eq!(copy["parameters"]["extra_vars"]["stored"], "yes");
    assert_eq!(copy["parameters"]["source_job_id"], "prompt-source");

    for body in [
        json!({"spec": {"tags": "other"}}),
        json!({"extra_vars": {"changed": "yes"}}),
        json!({"inventory_id": inventory_id}),
        json!({"credential_ids": []}),
    ] {
        let (status, denied, _) = call(
            &app,
            "POST",
            "/api/jobs/prompt-source/relaunch",
            Some(&cookie),
            Some(&team),
            Some(body.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {denied}");
        assert_eq!(denied["error"], "field_is_not_prompted", "{body}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_refuses_a_finished_job_and_still_cancels_a_pending_one() {
    let harness = TestApp::boot("cancel-finished", Options::default());
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;

    for status_name in ["successful", "failed", "canceled"] {
        let id = format!("cancel-{status_name}");
        seed_finished_job(
            &harness,
            &id,
            &team,
            None,
            "shell",
            status_name,
            &json!({}),
            &json!([]),
        )
        .await;
        let (status, refused, _) = call(
            &app,
            "POST",
            &format!("/api/jobs/{id}/cancel"),
            Some(&cookie),
            Some(&team),
            Some(json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "job_is_not_running", "{refused}");
        let (status, job, _) = call(
            &app,
            "GET",
            &format!("/api/jobs/{id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{job}");
        assert_eq!(job["status"], status_name, "{job}");
    }

    seed_finished_job(
        &harness,
        "cancel-pending",
        &team,
        None,
        "shell",
        "pending",
        &json!({}),
        &json!([]),
    )
    .await;
    let (status, canceled, _) = call(
        &app,
        "POST",
        "/api/jobs/cancel-pending/cancel",
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled", "{canceled}");
    let (status, job, _) = call(
        &app,
        "GET",
        "/api/jobs/cancel-pending",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    assert_eq!(job["status"], "canceled", "{job}");
    assert!(
        job["events"]
            .as_array()
            .expect("events")
            .iter()
            .any(|event| event["line"] == "Cancel requested."),
        "{job}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn relaunch_rejects_unfinished_jobs_and_deleted_credentials() {
    let harness = TestApp::boot("relaunch-gates", Options::default());
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Gate",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();
    let (status, credential, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Deleted SSH",
            "kind": "ssh",
            "secret": {"username": "deploy", "password": "deleted-pass"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{credential}");
    let credential_id = credential["id"].as_str().unwrap().to_string();
    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/credentials/{credential_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let parameters = json!({
        "template_id": template_id,
        "template_name": "Gate",
        "tool": "shell",
        "entrypoint": "",
        "credential_id": credential_id,
        "credential_name": "Deleted SSH",
        "credential_kind": "ssh",
        "credentials": [{"id": credential_id, "name": "Deleted SSH", "kind": "ssh"}],
        "extra_vars": {},
        "spec": {"script": "true"}
    });
    for status_name in ["pending", "running", "successful"] {
        seed_finished_job(
            &harness,
            &format!("gate-{status_name}"),
            &team,
            Some(&template_id),
            "shell",
            status_name,
            &parameters,
            &json!([]),
        )
        .await;
    }
    for status_name in ["pending", "running"] {
        let (status, denied, _) = call(
            &app,
            "POST",
            &format!("/api/jobs/gate-{status_name}/relaunch"),
            Some(&cookie),
            Some(&team),
            Some(json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{status_name}: {denied}");
        assert_eq!(
            denied["error"],
            "only_a_failed_or_canceled_job_can_be_relaunched"
        );
    }
    let (status, denied, _) = call(
        &app,
        "POST",
        "/api/jobs/gate-successful/relaunch",
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{denied}");
    assert_eq!(denied["error"], "not_found");

    let viewer_cookie = seed_viewer(&app, &cookie, &team, "relaunch-viewer").await;
    let (status, denied, _) = call(
        &app,
        "POST",
        "/api/jobs/gate-successful/relaunch",
        Some(&viewer_cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_failed_hosts_is_rejected_when_no_hosts_were_stored() {
    let harness = TestApp::boot("relaunch-hosts", Options::default());
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;
    let (status, inventory, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Hosts", "body": "[web]\nweb-1\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{inventory}");
    let inventory_id = inventory["id"].as_str().unwrap().to_string();
    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Healed",
            "tool": "ansible",
            "entrypoint": "site.yml",
            "inventory_id": inventory_id,
            "no_environment": true,
            "spec": {"job_type": "run"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();
    let parameters = json!({
        "template_id": template_id,
        "template_name": "Healed",
        "tool": "ansible",
        "entrypoint": "site.yml",
        "inventory_id": inventory_id,
        "inventory_name": "Hosts",
        "extra_vars": {},
        "spec": {"job_type": "run"}
    });
    seed_finished_job(
        &harness,
        "healthy-source",
        &team,
        Some(&template_id),
        "ansible",
        "successful",
        &parameters,
        &json!([]),
    )
    .await;
    let (status, denied, _) = call(
        &app,
        "POST",
        "/api/jobs/healthy-source/relaunch",
        Some(&cookie),
        Some(&team),
        Some(json!({"only_failed_hosts": true})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{denied}");
    assert_eq!(denied["error"], "no_failed_hosts_are_stored_for_this_job");
}

#[tokio::test(flavor = "multi_thread")]
async fn prompt_on_launch_overrides_the_job_and_keeps_the_template() {
    let dir = temp_dir("prompt");
    let mut cfg = config(&dir, &Options::default());
    cfg.local_jobs = LocalJobs::Admins;
    let state = koreograf::boot(cfg).unwrap();
    let app = koreograf::router(state);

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

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Prompted",
            "tool": "ansible",
            "entrypoint": "site.yml",
            "prompt_on_launch": true,
            "extra_vars": {"keep": "template"},
            "spec": {"job_type": "run", "tags": "ping", "limit": "web", "forks": 5, "diff": true}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    assert_eq!(template["prompt_on_launch"], true);
    let template_id = template["id"].as_str().unwrap();

    let (status, denied, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Quiet",
            "tool": "ansible",
            "entrypoint": "site.yml",
            "spec": {"limit": "web"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{denied}");
    assert_eq!(denied["prompt_on_launch"], false);
    let quiet_id = denied["id"].as_str().unwrap();
    let (status, blocked, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{quiet_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}, "spec": {"limit": "db"}})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{blocked}");
    assert_eq!(blocked["error"], "prompt_on_launch_is_off");

    let (status, shell, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Prompt shell",
            "tool": "shell",
            "entrypoint": "",
            "prompt_on_launch": true,
            "spec": {"script": "true"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{shell}");
    let shell_id = shell["id"].as_str().unwrap();
    let (status, shell_denied, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{shell_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}, "spec": {"limit": "db"}})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{shell_denied}");
    assert_eq!(shell_denied["error"], "launch_fields_are_only_for_ansible");

    let (status, inventory, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Prompt hosts", "body": "[web]\nweb-1\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{inventory}");
    let inventory_id = inventory["id"].as_str().unwrap();
    let (status, credential, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Prompt SSH",
            "kind": "ssh",
            "secret": {"username": "deploy", "password": "prompt-ssh-pass"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{credential}");
    assert!(
        !credential.to_string().contains("prompt-ssh-pass"),
        "response echoed the secret"
    );
    let credential_id = credential["id"].as_str().unwrap();
    let (status, other_team, _) = call(
        &app,
        "POST",
        "/api/teams",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Other prompt team"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other_team}");
    let other = other_team["id"].as_str().unwrap();
    let (status, foreign_inventory, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(other),
        Some(json!({"name": "Foreign hosts", "body": "[db]\ndb-1\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{foreign_inventory}");
    let foreign_inventory_id = foreign_inventory["id"].as_str().unwrap();
    let (status, foreign_credential, _) = call(
        &app,
        "POST",
        "/api/credentials",
        Some(&cookie),
        Some(other),
        Some(json!({
            "name": "Foreign SSH",
            "kind": "ssh",
            "secret": {"username": "other", "password": "foreign-ssh-pass"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{foreign_credential}");
    let foreign_credential_id = foreign_credential["id"].as_str().unwrap();
    let (status, wrong_inventory, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}, "inventory_id": foreign_inventory_id})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{wrong_inventory}");
    assert_eq!(wrong_inventory["error"], "not_found");
    let (status, wrong_credential, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}, "credential_ids": [foreign_credential_id]})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{wrong_credential}");
    assert_eq!(wrong_credential["error"], "not_found");

    let (status, launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "extra_vars": {"from_launch": "yes"},
            "inventory_id": inventory_id,
            "credential_ids": [credential_id],
            "spec": {
                "limit": "db",
                "tags": "heal",
                "skip_tags": "",
                "job_type": "check",
                "verbosity": 1
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");
    let job_id = launched["id"].as_str().unwrap();
    assert_eq!(launched["parameters"]["spec"]["limit"], "db");
    assert_eq!(launched["parameters"]["spec"]["tags"], "heal");
    assert_eq!(launched["parameters"]["spec"]["job_type"], "check");
    assert_eq!(launched["parameters"]["spec"]["verbosity"], 1);
    assert_eq!(launched["parameters"]["spec"]["forks"], 5);
    assert_eq!(launched["parameters"]["spec"]["diff"], true);
    assert!(launched["parameters"]["spec"].get("skip_tags").is_none());
    assert_eq!(launched["parameters"]["extra_vars"]["keep"], "template");
    assert_eq!(launched["parameters"]["extra_vars"]["from_launch"], "yes");
    assert_eq!(launched["parameters"]["inventory_id"], inventory_id);
    assert_eq!(launched["parameters"]["inventory_name"], "Prompt hosts");
    assert_eq!(launched["parameters"]["credential_id"], credential_id);
    assert_eq!(
        launched["parameters"]["credentials"][0]["id"],
        credential_id
    );
    assert!(
        !launched.to_string().contains("prompt-ssh-pass"),
        "job echoed the secret"
    );
    let _ = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;

    let (status, stored, _) = call(
        &app,
        "GET",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stored}");
    let row = stored
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == template_id)
        .unwrap();
    assert_eq!(row["prompt_on_launch"], true);
    assert_eq!(row["spec"]["limit"], "web");
    assert_eq!(row["spec"]["tags"], "ping");
    assert_eq!(row["spec"]["job_type"], "run");
    assert_eq!(row["extra_vars"]["keep"], "template");
    assert!(row["extra_vars"].get("from_launch").is_none());
    assert!(row["inventory_id"].is_null());
    assert!(row.get("credential_id").is_none_or(Value::is_null));
    assert!(row["credential_ids"].as_array().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn launch_with_options_overrides_a_template_without_prompt_on_launch() {
    let harness = TestApp::boot("launch-options", Options::default());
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
        Some(json!({"name": "Options hosts", "body": "[web]\nweb-1\n"})),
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
            "name": "Options",
            "tool": "ansible",
            "entrypoint": "site.yml",
            "inventory_id": inventory_id,
            "extra_vars": {"keep": "template"},
            "spec": {"job_type": "run", "tags": "ping", "limit": "web"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    assert_eq!(template["prompt_on_launch"], false);
    let template_id = template["id"].as_str().unwrap();

    let (status, blocked, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}, "spec": {"limit": "db", "tags": "heal"}})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{blocked}");
    assert_eq!(blocked["error"], "prompt_on_launch_is_off");

    let (status, launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "extra_vars": {"from_launch": "yes"},
            "spec": {"limit": "db", "tags": "heal", "job_type": "check"},
            "launch_with_options": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");
    let job_id = launched["id"].as_str().unwrap();
    assert_eq!(launched["parameters"]["spec"]["limit"], "db");
    assert_eq!(launched["parameters"]["spec"]["tags"], "heal");
    assert_eq!(launched["parameters"]["spec"]["job_type"], "check");
    assert_eq!(launched["parameters"]["extra_vars"]["keep"], "template");
    assert_eq!(launched["parameters"]["extra_vars"]["from_launch"], "yes");
    let _ = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;

    let (status, stored, _) = call(
        &app,
        "GET",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stored}");
    let row = stored
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == template_id)
        .unwrap();
    assert_eq!(row["prompt_on_launch"], false);
    assert_eq!(row["spec"]["limit"], "web");
    assert_eq!(row["spec"]["tags"], "ping");
    assert_eq!(row["spec"]["job_type"], "run");
    assert_eq!(row["extra_vars"]["keep"], "template");
    assert!(row["extra_vars"].get("from_launch").is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn options_launch_passes_the_local_runner_gate() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-options-gate-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let (app, cookie, team, template_id) = launch_options_admin_app(&dir).await;

    let (status, launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "spec": {"limit": "db", "tags": "heal", "job_type": "check"},
            "launch_with_options": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");
    let job_id = launched["id"].as_str().unwrap();
    assert_eq!(launched["parameters"]["launch_with_options"], true);
    assert_eq!(launched["parameters"]["spec"]["limit"], "db");
    assert_eq!(launched["parameters"]["spec"]["tags"], "heal");
    assert_eq!(launched["parameters"]["spec"]["job_type"], "check");
    let _ = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;

    let (status, stored, _) = call(
        &app,
        "GET",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stored}");
    let stored = stored
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == template_id.as_str())
        .unwrap();
    assert_eq!(stored["spec"]["limit"], "web");
    assert_eq!(stored["spec"]["tags"], "ping");
    assert_eq!(stored["spec"]["job_type"], "run");
    assert_eq!(stored["prompt_on_launch"], false);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn options_launch_relaunch_passes_the_local_runner_gate() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("koreograf-options-relaunch-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let (app, cookie, team, template_id) = launch_options_admin_app(&dir).await;

    let (status, launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "spec": {"limit": "db", "tags": "heal"},
            "launch_with_options": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");
    let job_id = launched["id"].as_str().unwrap();
    let _ = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;

    let (status, again, _) = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/relaunch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{again}");
    assert_ne!(again["id"], job_id);
    assert_eq!(again["trigger"], "relaunch");
    assert_eq!(again["parameters"]["launch_with_options"], true);
    assert_eq!(again["parameters"]["spec"]["limit"], "db");
    assert_eq!(again["parameters"]["spec"]["tags"], "heal");
    let _ = call(
        &app,
        "POST",
        &format!("/api/jobs/{}/cancel", again["id"].as_str().unwrap()),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn ansible_launch_requires_an_inventory() {
    let harness = TestApp::boot("inventory-required", Options::default());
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

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Needs inventory",
            "tool": "ansible",
            "entrypoint": "site.yml"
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
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    assert_eq!(rejected["error"], "inventory_is_required");

    let (status, inventory, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Required hosts", "body": "[web]\nweb-1\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{inventory}");
    let inventory_id = inventory["id"].as_str().unwrap();

    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/templates/{template_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Needs inventory",
            "tool": "ansible",
            "entrypoint": "site.yml",
            "inventory_id": inventory_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");

    let (status, launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");
    let job_id = launched["id"].as_str().unwrap();
    assert_eq!(launched["parameters"]["inventory_id"], inventory_id);
    let _ = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;

    let (status, shell, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "No inventory shell",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{shell}");
    let shell_id = shell["id"].as_str().unwrap();
    let (status, shell_launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{shell_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{shell_launched}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn oversized_job_output_keeps_the_recap_in_the_download() {
    let dir = temp_dir("output");
    let mut cfg = config(&dir, &Options::default());
    cfg.job_output_lines = 100;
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
    let script = "i=1\nwhile [ \"$i\" -le 140 ]; do\n  printf 'bulk-%s\\n' \"$i\"\n  i=$((i + 1))\ndone\nprintf '%s\\n' 'fatal: [ghost]: FAILED! => {}'\nprintf '%s\\n' 'PLAY RECAP'\nprintf '%s\\n' 'web-9 : ok=1 changed=0 unreachable=0 failed=1 skipped=0 rescued=0 ignored=0'\nprintf '%s\\n' 'MARKER-TAIL-19'\nexit 1\n";
    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Overflow",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": script}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap();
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
    let job_id = launched["id"].as_str().unwrap();
    let mut failed = Value::Null;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let (status, body, _) = call(
            &app,
            "GET",
            &format!("/api/jobs/{job_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if body["status"] == "failed" || body["status"] == "successful" {
            failed = body;
            break;
        }
    }
    assert_eq!(failed["status"], "failed", "{failed}");
    assert_eq!(failed["failed_hosts"], json!(["web-9"]));
    let events = failed["events"].as_array().unwrap();
    assert!(events.iter().any(|event| event["line"]
        .as_str()
        .unwrap_or("")
        .contains("MARKER-TAIL-19")));
    let output_request = Request::builder()
        .method("GET")
        .uri(format!("/api/jobs/{job_id}/output"))
        .header("cookie", &cookie)
        .header("x-team-id", &team)
        .body(Body::empty())
        .unwrap();
    let output = app.clone().oneshot(output_request).await.unwrap();
    assert_eq!(output.status(), StatusCode::OK);
    let output_body = output.into_body().collect().await.unwrap().to_bytes();
    let output_text = String::from_utf8_lossy(&output_body);
    assert!(output_text.contains("MARKER-TAIL-19"), "{output_text}");
    assert!(output_text.contains("bulk-1"), "{output_text}");
    assert!(
        output_text.contains("limit 100; kept the first 75 and the last 25"),
        "{output_text}"
    );
    assert!(!output_text.contains("bulk-80"), "{output_text}");
    assert!(
        !output_text.contains("Further output is discarded (limit"),
        "{output_text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_operator_cannot_start_a_local_job_or_an_arbitrary_path() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = temp_dir("local-admin");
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

    let (status, denied, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{health_id}/launch"),
        Some(&operator_cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{denied}");
    assert_eq!(denied["error"], "local_runs_are_limited_to_administrators");

    let outside = std::env::temp_dir().join(format!("koreograf-outside-{nanos}"));
    std::fs::create_dir_all(&outside).unwrap();
    let (status, path_denied, _) = call(
        &app,
        "POST",
        "/api/projects",
        Some(&operator_cookie),
        Some(&team),
        Some(json!({
            "name": "Operator path",
            "source_type": "path",
            "source": outside.display().to_string()
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{path_denied}");
    assert_eq!(
        path_denied["error"],
        "path_projects_are_limited_to_administrators"
    );
    let (status, etc_denied, _) = call(
        &app,
        "POST",
        "/api/projects",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Etc",
            "source_type": "path",
            "source": "/etc"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{etc_denied}");
    assert_eq!(etc_denied["error"], "the_project_path_is_not_allowed");

    let health = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "Healthcheck")
        .unwrap()
        .clone();
    let (status, edited, _) = call(
        &app,
        "PUT",
        &format!("/api/templates/{health_id}"),
        Some(&operator_cookie),
        Some(&team),
        Some(template_write_body(&health)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    let (status, blocked, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{health_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{blocked}");
    assert_eq!(blocked["error"], "local_runs_are_limited_to_administrators");
    let (status, restored, _) = call(
        &app,
        "PUT",
        &format!("/api/templates/{health_id}"),
        Some(&cookie),
        Some(&team),
        Some(template_write_body(&health)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{restored}");

    let finished = launch_and_wait(&app, &cookie, &team, &health_id).await;
    assert_eq!(finished["status"], "successful", "{}", finished["events"]);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside);
}

#[tokio::test(flavor = "multi_thread")]
async fn job_list_pages_searches_filters_and_reloads_the_hash() {
    let harness = TestApp::boot_sqlite("job-list", Options::default());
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
    {
        let db = state.db().expect("database");
        for index in 0..60 {
            let id = format!("job-{index:02}");
            let name = format!("Job {index:02}");
            let tool = ["shell", "ansible", "opentofu"][index % 3];
            let job_status = if index % 5 == 0 {
                "failed"
            } else {
                "successful"
            };
            let trigger = if index % 2 == 0 { "manual" } else { "schedule" };
            let created = format!("2026-02-01T00:{index:02}:00Z");
            db.execute(
                "INSERT INTO jobs (
                    id, team_id, name, tool, status, extra_vars, launched_by, trigger,
                    created_at, finished_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, '{}', 'admin', ?6, ?7, ?7)",
                (
                    id.as_str(),
                    team.as_str(),
                    name.as_str(),
                    tool,
                    job_status,
                    trigger,
                    created.as_str(),
                ),
            )
            .unwrap();
        }
    }

    let (status, page, _) = call(
        &app,
        "GET",
        "/api/jobs?limit=25&offset=25",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["total"], 60);
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 25);
    assert_eq!(items[0]["id"], "job-34");

    let (status, found, _) = call(
        &app,
        "GET",
        "/api/jobs?q=Job%2005&limit=25",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["total"], 1);
    assert_eq!(found["items"][0]["id"], "job-05");

    let (status, failed, _) = call(
        &app,
        "GET",
        "/api/jobs?status=failed&limit=100",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{failed}");
    assert_eq!(failed["total"], 12);
    assert!(failed["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|job| job["status"] == "failed"));

    let (status, combined, _) = call(
        &app,
        "GET",
        "/api/jobs?status=failed&tool=shell&limit=100",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{combined}");
    assert_eq!(combined["total"], 4);

    let (status, bad, _) = call(
        &app,
        "GET",
        "/api/jobs?since=not-a-date",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    assert_eq!(bad["error"], "invalid_query_parameter");
    assert_eq!(bad["vars"]["field"], "since");

    {
        let db = state.db().expect("database");
        db.execute(
            "INSERT INTO jobs (
                id, team_id, name, tool, status, extra_vars, launched_by, trigger,
                started_at, finished_at, created_at
             ) VALUES ('job-window', ?1, 'Window job', 'shell', 'successful',
                '{}', 'admin', 'manual', '2026-02-02T23:00:00Z',
                '2026-02-03T12:00:00Z', '2026-01-31T00:00:00Z')",
            (team.as_str(),),
        )
        .unwrap();
        db.execute(
            "INSERT INTO jobs (
                id, team_id, name, tool, status, extra_vars, launched_by, trigger,
                started_at, finished_at, created_at
             ) VALUES ('job-span', ?1, 'Span job', 'shell', 'successful',
                '{}', 'admin', 'manual', '2026-01-01T00:00:00Z',
                '2026-03-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            (team.as_str(),),
        )
        .unwrap();
    }
    let (status, window, _) = call(
        &app,
        "GET",
        "/api/jobs?since=2026-02-03T00:00:00Z&until=2026-02-04T00:00:00Z",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{window}");
    assert_eq!(window["total"], 1);
    assert_eq!(window["items"][0]["id"], "job-window");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relative_data_dir_can_run_a_local_shell_job() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let relative = std::path::PathBuf::from(format!("target/koreograf-rel-{nanos}"));
    assert!(relative.is_relative());
    std::fs::create_dir_all(&relative).unwrap();
    let state = koreograf::boot(config(&relative, &Options::default())).unwrap();
    let data_dir = state.cfg.data_dir.clone();
    assert!(data_dir.is_absolute(), "{}", data_dir.display());
    assert!(
        data_dir.ends_with(format!("koreograf-rel-{nanos}")),
        "{}",
        data_dir.display()
    );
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
    let health_id = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "Healthcheck")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let job = launch_and_wait(&app, &cookie, team, health_id).await;
    assert_eq!(job["status"], "successful", "{}", job["events"]);
    assert!(
        has_line(&job, "stdout", "healthcheck ok"),
        "{}",
        job["events"]
    );
    assert!(has_line(
        &job,
        "stdout",
        "KOREOGRAF Shell script: health.sh"
    ));
    assert!(has_line(&job, "system", "Local run on the controller."));
    let events = job["events"].to_string();
    assert!(!events.contains("Shell-Skript"), "{events}");
    assert!(!events.contains("cannot open"), "{events}");
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_stops_the_local_process_group() {
    let harness = TestApp::boot("cancel", Options::default());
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
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Sleeper",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "sleep 30\necho should-not-run\n"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let template_id = created["id"].as_str().unwrap();
    let (status, job, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{job}");
    let job_id = job["id"].as_str().unwrap();
    let mut pid = String::new();
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (status, body, _) = call(
            &app,
            "GET",
            &format!("/api/jobs/{job_id}"),
            Some(&cookie),
            Some(team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if let Some(found) = body["events"].as_array().and_then(|events| {
            events.iter().find_map(|event| {
                event["line"]
                    .as_str()
                    .and_then(|line| line.strip_prefix("Process group "))
                    .and_then(|line| line.strip_suffix('.'))
                    .map(str::to_string)
            })
        }) {
            pid = found;
            break;
        }
    }
    assert!(!pid.is_empty(), "process group was not logged");
    let (status, canceled, _) = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled");
    let proc = std::path::PathBuf::from(format!("/proc/{pid}"));
    let mut gone = false;
    for _ in 0..40 {
        if !proc.exists() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(gone, "process {pid} is still running");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, body, _) = call(
        &app,
        "GET",
        &format!("/api/jobs/{job_id}"),
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "canceled");
    let events = body["events"].to_string();
    assert!(events.contains("Cancel requested."), "{events}");
    assert!(!events.contains("should-not-run"), "{events}");
    assert!(!events.contains("Exit code: "), "{events}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn jobs_that_end_before_execution_are_still_counted() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let harness = TestApp::boot("finished-early", Options::default());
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

    let missing = format!("file:///tmp/koreograf-missing-{nanos}");
    let (status, project, _) = call(
        &app,
        "POST",
        "/api/projects",
        Some(&cookie),
        Some(team),
        Some(json!({"name": "Unsynced", "source_type": "git", "source": missing})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().unwrap();
    let (status, inventory, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(team),
        Some(json!({"name": "Unsynced hosts", "body": "[all]\nlocalhost\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{inventory}");
    let inventory_id = inventory["id"].as_str().unwrap();
    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Not synced",
            "tool": "ansible",
            "project_id": project_id,
            "inventory_id": inventory_id,
            "entrypoint": "site.yml",
            "update_on_launch": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap();
    let failed = launch_and_wait(&app, &cookie, team, template_id).await;
    assert_eq!(failed["status"], "failed", "{}", failed["events"]);
    assert!(has_line(&failed, "system", "Sync the Git project first."));
    let metrics = metrics_text(&app).await;
    assert!(
        metrics.contains(
            "koreograf_jobs_finished_total{tool=\"ansible\",playbook=\"site.yml\",status=\"failed\"} 1"
        ),
        "{metrics}"
    );
    assert!(
        !metrics.contains("koreograf_jobs_started_total{tool=\"ansible\",playbook=\"site.yml\""),
        "{metrics}"
    );

    let (status, sleeper, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Pending sleeper",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "sleep 30\necho should-not-run\n"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sleeper}");
    let sleeper_id = sleeper["id"].as_str().unwrap();
    let (status, job, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{sleeper_id}/launch"),
        Some(&cookie),
        Some(team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{job}");
    let job_id = job["id"].as_str().unwrap();
    let (status, canceled, _) = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled");

    let mut metrics = String::new();
    for _ in 0..20 {
        metrics = metrics_text(&app).await;
        if finished_total(&metrics, "canceled") >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(finished_total(&metrics, "canceled"), 1, "{metrics}");

    tokio::time::sleep(Duration::from_millis(400)).await;
    let (status, body, _) = call(
        &app,
        "GET",
        &format!("/api/jobs/{job_id}"),
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "canceled");
    let events = body["events"].to_string();
    assert!(!events.contains("should-not-run"), "{events}");
    if let Some(pid) = body["events"].as_array().and_then(|events| {
        events.iter().find_map(|event| {
            event["line"]
                .as_str()
                .and_then(|line| line.strip_prefix("Process group "))
                .and_then(|line| line.strip_suffix('.'))
                .map(str::to_string)
        })
    }) {
        let proc = std::path::PathBuf::from(format!("/proc/{pid}"));
        for _ in 0..40 {
            if !proc.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!proc.exists(), "process {pid} is still running");
    }
    let metrics = metrics_text(&app).await;
    assert_eq!(finished_total(&metrics, "canceled"), 1, "{metrics}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_kills_a_child_that_ignores_term() {
    let harness = TestApp::boot("cancel-trap", Options::default());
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
    let script = "( trap '' TERM; sleep 30 & echo $! > \"$KOREOGRAF_WORK/hold.pid\"; wait; echo ran > \"$KOREOGRAF_WORK/marker\" ) &\nwait\n";
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Trap",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": script}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let template_id = created["id"].as_str().unwrap();
    let (status, job, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{job}");
    let job_id = job["id"].as_str().unwrap();
    let hold = dir.join("jobs").join(job_id).join("hold.pid");
    let marker = dir.join("jobs").join(job_id).join("marker");
    let mut holder = String::new();
    for _ in 0..50 {
        if let Ok(text) = std::fs::read_to_string(&hold) {
            holder = text.trim().to_string();
            if !holder.is_empty() {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        !holder.is_empty(),
        "the child that ignores TERM did not start"
    );
    let (status, canceled, _) = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled");
    let mut gone = false;
    for _ in 0..40 {
        let cmdline = std::fs::read_to_string(format!("/proc/{holder}/cmdline")).ok();
        if cmdline
            .as_deref()
            .is_none_or(|text| text.is_empty() || !text.contains("sleep"))
        {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(gone, "child {holder} was still running 4s after cancel");
    assert!(!marker.exists(), "the child kept running after cancel");
    let (status, body, _) = call(
        &app,
        "GET",
        &format!("/api/jobs/{job_id}"),
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "canceled");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_kills_a_detached_child_that_ignores_term() {
    let harness = TestApp::boot("cancel-detached", Options::default());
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
    // /bin/true is external, so a shell that buffers stdout flushes the
    // start line before it waits. Output after cancel is discarded.
    let script = "( trap '' TERM; sleep 45 & echo $! > \"$KOREOGRAF_WORK/hold.pid\"; wait; echo detached-after > \"$KOREOGRAF_WORK/marker\" ) >/dev/null 2>&1 &\necho detached-start\n/bin/true\nwait\n";
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(team),
        Some(json!({
            "name": "Detached",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": script}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let template_id = created["id"].as_str().unwrap();
    let (status, job, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{template_id}/launch"),
        Some(&cookie),
        Some(team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{job}");
    let job_id = job["id"].as_str().unwrap();
    let hold = dir.join("jobs").join(job_id).join("hold.pid");
    let marker = dir.join("jobs").join(job_id).join("marker");
    let mut holder = String::new();
    let mut started = false;
    for _ in 0..50 {
        if holder.is_empty() {
            if let Ok(text) = std::fs::read_to_string(&hold) {
                let text = text.trim().to_string();
                if !text.is_empty() {
                    holder = text;
                }
            }
        }
        if !started {
            let (status, body, _) = call(
                &app,
                "GET",
                &format!("/api/jobs/{job_id}"),
                Some(&cookie),
                Some(team),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            if body["events"].to_string().contains("detached-start") {
                started = true;
            }
        }
        if !holder.is_empty() && started {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        !holder.is_empty(),
        "the detached child that ignores TERM did not start"
    );
    assert!(started, "the job did not log detached-start before cancel");
    let (status, canceled, _) = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled");
    let mut gone = false;
    for _ in 0..50 {
        let cmdline = std::fs::read_to_string(format!("/proc/{holder}/cmdline")).ok();
        if cmdline
            .as_deref()
            .is_none_or(|text| text.is_empty() || !text.contains("sleep"))
        {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        gone,
        "detached child {holder} was still running 5s after cancel"
    );
    assert!(
        !marker.exists(),
        "the detached child kept running after cancel"
    );
    let (status, body, _) = call(
        &app,
        "GET",
        &format!("/api/jobs/{job_id}"),
        Some(&cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "canceled");
    let events = body["events"].to_string();
    assert!(events.contains("detached-start"), "{events}");
    assert!(!events.contains("detached-after"), "{events}");
    let _ = std::fs::remove_dir_all(&dir);
}

const RESTARTED_LINE: &str = "The server restarted before this job finished.";

fn interrupted_rows(team: &str) -> String {
    format!(
        "INSERT INTO jobs (
            id, team_id, name, tool, status, extra_vars, launched_by, trigger,
            started_at, finished_at, created_at
         ) VALUES
            ('recovery-running', '{team}', 'Running', 'shell', 'running', '{{}}',
             'admin', 'manual', '2026-01-01T00:00:00Z', NULL, '2026-01-01T00:00:00Z'),
            ('recovery-pending', '{team}', 'Pending', 'shell', 'pending', '{{}}',
             'admin', 'manual', NULL, NULL, '2026-01-01T00:00:00Z'),
            ('recovery-done', '{team}', 'Done', 'shell', 'successful', '{{}}',
             'admin', 'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:01:00Z',
             '2026-01-01T00:00:00Z');
         INSERT INTO workflow_jobs (
            id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
            created_at, finished_at
         ) VALUES
            ('recovery-run', NULL, '{team}', 'Run', 'running', '{{}}', 'admin', 'manual',
             '2026-01-01T00:00:00Z', NULL),
            ('recovery-run-done', NULL, '{team}', 'Done run', 'successful', '{{}}',
             'admin', 'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:01:00Z');
         INSERT INTO workflow_nodes (workflow_job_id, node_id, phase, job_id) VALUES
            ('recovery-run', 'running-node', 'running', NULL),
            ('recovery-run', 'pending-node', 'pending', NULL),
            ('recovery-run', 'done-node', 'successful', NULL),
            ('recovery-run-done', 'done-node', 'successful', NULL);"
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_boot_fails_jobs_and_workflow_runs_a_stopped_process_left() {
    let mut harness = TestApp::boot("recovery", Options::default());
    let team = harness
        .sql_text("SELECT id FROM teams ORDER BY id LIMIT 1")
        .await
        .remove(0);
    harness.execute_sql(&interrupted_rows(&team)).await;

    harness.reboot();

    for id in ["recovery-running", "recovery-pending"] {
        let count = harness
            .sql_i64(&format!(
                "SELECT COUNT(*) FROM jobs
                 WHERE id = '{id}' AND status = 'failed' AND finished_at IS NOT NULL"
            ))
            .await;
        assert_eq!(count, 1, "{id} was not reconciled");
        let events = harness
            .sql_i64(&format!(
                "SELECT COUNT(*) FROM job_events
                 WHERE job_id = '{id}' AND stream = 'system' AND line = '{RESTARTED_LINE}'"
            ))
            .await;
        assert_eq!(events, 1, "{id} has no restart event");
    }
    assert_eq!(
        harness
            .sql_i64(
                "SELECT COUNT(*) FROM jobs
                 WHERE id = 'recovery-done' AND status = 'successful'
                   AND finished_at = '2026-01-01T00:01:00Z'"
            )
            .await,
        1
    );
    assert_eq!(
        harness
            .sql_i64("SELECT COUNT(*) FROM job_events WHERE job_id = 'recovery-done'")
            .await,
        0
    );
    assert_eq!(
        harness
            .sql_i64(
                "SELECT COUNT(*) FROM workflow_jobs
                 WHERE id = 'recovery-run' AND status = 'failed' AND finished_at IS NOT NULL"
            )
            .await,
        1
    );
    assert_eq!(
        harness
            .sql_i64(
                "SELECT COUNT(*) FROM workflow_jobs
                 WHERE id = 'recovery-run-done' AND status = 'successful'
                   AND finished_at = '2026-01-01T00:01:00Z'"
            )
            .await,
        1
    );
    for (node, phase) in [
        ("running-node", "failed"),
        ("pending-node", "skipped"),
        ("done-node", "successful"),
    ] {
        assert_eq!(
            harness
                .sql_text(&format!(
                    "SELECT phase FROM workflow_nodes
                     WHERE workflow_job_id = 'recovery-run' AND node_id = '{node}'"
                ))
                .await,
            vec![phase.to_string()],
            "{node} kept an unfinished phase"
        );
    }

    let (status, me, cookie) = call(
        &harness.app,
        "POST",
        "/api/login",
        None,
        None,
        Some(json!({"username": "admin", "password": "test-admin-pass"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let cookie = cookie.expect("session cookie");
    let (status, job, _) = call(
        &harness.app,
        "GET",
        "/api/jobs/recovery-running",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    assert_eq!(job["status"], "failed");
    assert!(job["finished_at"].is_string(), "{job}");
    assert!(job["events"].to_string().contains(RESTARTED_LINE), "{job}");

    let jobs = harness
        .sql_text("SELECT id || '=' || COALESCE(finished_at, '') FROM jobs ORDER BY id")
        .await;
    let runs = harness
        .sql_text("SELECT id || '=' || COALESCE(finished_at, '') FROM workflow_jobs ORDER BY id")
        .await;
    let nodes = harness
        .sql_text(
            "SELECT workflow_job_id || '=' || node_id || '=' || phase
             FROM workflow_nodes ORDER BY workflow_job_id, node_id",
        )
        .await;
    harness.reboot();
    assert_eq!(
        harness
            .sql_text("SELECT id || '=' || COALESCE(finished_at, '') FROM jobs ORDER BY id")
            .await,
        jobs
    );
    assert_eq!(
        harness
            .sql_text(
                "SELECT id || '=' || COALESCE(finished_at, '') FROM workflow_jobs ORDER BY id"
            )
            .await,
        runs
    );
    assert_eq!(
        harness
            .sql_text(
                "SELECT workflow_job_id || '=' || node_id || '=' || phase
                 FROM workflow_nodes ORDER BY workflow_job_id, node_id"
            )
            .await,
        nodes
    );
    for id in ["recovery-running", "recovery-pending"] {
        assert_eq!(
            harness
                .sql_i64(&format!(
                    "SELECT COUNT(*) FROM job_events WHERE job_id = '{id}'"
                ))
                .await,
            1,
            "{id} gained another event on the second boot"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_reconciliation_leaves_the_whole_set_running() {
    let mut harness = TestApp::boot_sqlite("recovery-rollback", Options::default());
    let team = harness
        .sql_text("SELECT id FROM teams ORDER BY id LIMIT 1")
        .await
        .remove(0);
    harness
        .execute_sql(&format!(
            "INSERT INTO jobs (
                id, team_id, name, tool, status, extra_vars, launched_by, trigger,
                started_at, created_at
             ) VALUES
                ('rollback-a', '{team}', 'A', 'shell', 'running', '{{}}', 'admin',
                 'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
                ('rollback-b', '{team}', 'B', 'shell', 'running', '{{}}', 'admin',
                 'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');"
        ))
        .await;
    harness
        .execute_sql(
            "CREATE TRIGGER fail_recovery_event BEFORE INSERT ON job_events
             WHEN NEW.job_id = 'rollback-b'
             BEGIN
               SELECT RAISE(ABORT, 'forced recovery failure');
             END;",
        )
        .await;

    assert!(harness.try_reboot().is_err());
    for id in ["rollback-a", "rollback-b"] {
        assert_eq!(
            harness
                .sql_i64(&format!(
                    "SELECT COUNT(*) FROM jobs
                     WHERE id = '{id}' AND status = 'running' AND finished_at IS NULL"
                ))
                .await,
            1,
            "{id} was half updated"
        );
        assert_eq!(
            harness
                .sql_i64(&format!(
                    "SELECT COUNT(*) FROM job_events WHERE job_id = '{id}'"
                ))
                .await,
            0,
            "{id} kept an event from the rolled-back transaction"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn shell_jobs_record_the_exit_code_and_keep_the_duration() {
    let harness = TestApp::boot("exit-code", Options::default());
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

    let exit_lines = |job: &Value| -> Vec<String> {
        job["events"]
            .as_array()
            .map(|events| {
                events
                    .iter()
                    .filter(|event| event["stream"] == "system")
                    .filter_map(|event| event["line"].as_str())
                    .filter(|line| line.starts_with("Exit code: "))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Exit two",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "printf 'bad\\n' >&2\nexit 2\n"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let failed = launch_and_wait(&app, &cookie, &team, template["id"].as_str().unwrap()).await;
    assert_eq!(failed["status"], "failed", "{}", failed["events"]);
    assert!(
        has_line(&failed, "system", "Exit code: 2"),
        "{}",
        failed["events"]
    );
    assert_eq!(exit_lines(&failed), vec!["Exit code: 2".to_string()]);
    let started = failed["started_at"].as_str().expect("started_at");
    let finished = failed["finished_at"].as_str().expect("finished_at");
    assert!(
        finished >= started,
        "the duration ends before the job starts: {started} -> {finished}"
    );

    let output_request = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/jobs/{}/output",
            failed["id"].as_str().unwrap()
        ))
        .header("cookie", &cookie)
        .header("x-team-id", &team)
        .body(Body::empty())
        .unwrap();
    let output = app.clone().oneshot(output_request).await.unwrap();
    assert_eq!(output.status(), StatusCode::OK);
    let output_body = output.into_body().collect().await.unwrap().to_bytes();
    let output_text = String::from_utf8_lossy(&output_body);
    assert!(output_text.contains("Exit code: 2"), "{output_text}");

    let (status, template, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Exit zero",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "echo ok\nexit 0\n"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let successful = launch_and_wait(&app, &cookie, &team, template["id"].as_str().unwrap()).await;
    assert_eq!(
        successful["status"], "successful",
        "{}",
        successful["events"]
    );
    assert!(
        has_line(&successful, "system", "Exit code: 0"),
        "{}",
        successful["events"]
    );
    assert_eq!(exit_lines(&successful), vec!["Exit code: 0".to_string()]);
    assert!(successful["started_at"].is_string(), "{successful}");
    assert!(successful["finished_at"].is_string(), "{successful}");

    let _ = std::fs::remove_dir_all(&dir);
}
