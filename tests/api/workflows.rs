use std::time::Duration;

use axum::http::StatusCode;
use serde_json::json;

use crate::common::call_cookie as call;

use crate::common::*;

#[test]
fn launching_a_workflow_answers() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let result = runtime.block_on(launch_demo_workflow());
        let _ = tx.send(result);
    });
    let (status, body, health) = rx.recv_timeout(Duration::from_secs(8)).unwrap_or_else(|_| {
        panic!("POST /api/workflows/{{id}}/launch held the database lock and stopped answering")
    });
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["name"], "Self-Heal Ablauf");
    assert_eq!(body["status"], "running");
    assert_eq!(body["nodes"].as_array().map(Vec::len), Some(3), "{body}");
    assert_eq!(health, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workflow_node_without_an_inventory_fails_before_launching() {
    let harness = TestApp::boot("wf-inventory", Options::default());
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
            "name": "Workflow needs inventory",
            "tool": "ansible",
            "entrypoint": "site.yml"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap();

    let (status, cycle, _) = call(
        &app,
        "POST",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Cyclic run",
            "description": "",
            "graph": {
                "nodes": [
                    {"id": "a", "template_id": template_id, "name": "A"},
                    {"id": "b", "template_id": template_id, "name": "B"}
                ],
                "edges": [
                    {"from": "a", "to": "b", "when": "success"},
                    {"from": "b", "to": "a", "when": "success"}
                ]
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(cycle["error"], "the_workflow_contains_a_cycle");

    let (status, workflow, _) = call(
        &app,
        "POST",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Needs inventory run",
            "description": "",
            "graph": {
                "nodes": [
                    {"id": "one", "template_id": template_id, "name": "one"}
                ],
                "edges": []
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    let workflow_id = workflow["id"].as_str().unwrap();

    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().unwrap();

    let mut finished = None;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let (status, body, _) = call(
            &app,
            "GET",
            &format!("/api/workflow-jobs/{run_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if matches!(
            body["status"].as_str(),
            Some("successful" | "failed" | "canceled")
        ) {
            finished = Some(body);
            break;
        }
    }
    let finished = finished.expect("workflow run did not finish");
    assert_eq!(finished["status"], "failed", "{finished}");
    let node = &finished["nodes"][0];
    assert_eq!(node["phase"], "failed", "{finished}");
    assert!(node["job_id"].is_null(), "{finished}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn workflow_node_can_override_template_parameters() {
    let harness = TestApp::boot("node-params", Options::default());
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
        .expect("Demo-Projekt")["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, test_inv, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Testsysteme", "body": "test-1 ansible_connection=local\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{test_inv}");
    let test_id = test_inv["id"].as_str().unwrap().to_string();

    let (status, prod_inv, _) = call(
        &app,
        "POST",
        "/api/inventories",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Produktion", "body": "prod-1 ansible_connection=local\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{prod_inv}");
    let prod_id = prod_inv["id"].as_str().unwrap().to_string();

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
            "inventory_id": test_id,
            "entrypoint": "site.yml",
            "extra_vars": {"stage": "template"},
            "spec": {"job_type": "run", "limit": "test", "forks": 5}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();

    let graph = json!({
        "nodes": [
            {
                "id": "test",
                "template_id": template_id,
                "name": "test",
                "x": 40,
                "y": 40,
                "convergence": "any"
            },
            {
                "id": "prod",
                "template_id": template_id,
                "name": "Produktion",
                "x": 280,
                "y": 40,
                "convergence": "any",
                "overrides": {
                    "inventory_id": prod_id,
                    "extra_vars": {"stage": "node"},
                    "spec": {"limit": "prod", "forks": null}
                }
            }
        ],
        "edges": [{"from": "test", "to": "prod", "when": "success"}]
    });
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Patch erst Test, dann Prod",
            "graph": graph
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let workflow_id = created["id"].as_str().unwrap().to_string();
    let prod = created["graph"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == "prod")
        .unwrap();
    assert_eq!(prod["overrides"]["inventory_id"], prod_id);
    assert_eq!(prod["overrides"]["spec"]["limit"], "prod");
    assert!(prod["overrides"]["spec"]["forks"].is_null());
    let test_node = created["graph"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == "test")
        .unwrap();
    assert!(test_node.get("overrides").is_none(), "{test_node}");

    let (status, missing, _) = call(
        &app,
        "PUT",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Patch erst Test, dann Prod",
            "graph": {
                "nodes": [{
                    "id": "prod",
                    "template_id": template_id,
                    "name": "Produktion",
                    "overrides": {"inventory_id": "missing"}
                }],
                "edges": []
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    assert_eq!(missing["error"], "not_found");

    let (status, bad_extra, _) = call(
        &app,
        "PUT",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Patch erst Test, dann Prod",
            "graph": {
                "nodes": [{
                    "id": "prod",
                    "template_id": template_id,
                    "name": "Produktion",
                    "overrides": {"extra_vars": [1]}
                }],
                "edges": []
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad_extra}");
    assert_eq!(bad_extra["error"], "extra_variables_must_be_a_json_object");

    let (status, kept, _) = call(
        &app,
        "GET",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["graph"]["edges"][0]["when"], "success");

    // Both nodes are roots so the launch does not wait for Ansible to finish.
    let mut roots = graph.clone();
    roots["edges"] = json!([]);
    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Patch erst Test, dann Prod",
            "graph": roots
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");

    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {"from": "run"}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");

    let mut test_job = None;
    let mut prod_job = None;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (status, jobs, _) =
            call(&app, "GET", "/api/jobs", Some(&cookie), Some(&team), None).await;
        assert_eq!(status, StatusCode::OK, "{jobs}");
        for job in jobs["items"].as_array().unwrap() {
            if job["workflow_node_id"] == "test" {
                test_job = Some(job.clone());
            }
            if job["workflow_node_id"] == "prod" {
                prod_job = Some(job.clone());
            }
        }
        if test_job.is_some() && prod_job.is_some() {
            break;
        }
    }
    let test_job = test_job.expect("test node job");
    let prod_job = prod_job.expect("prod node job");
    assert_eq!(test_job["parameters"]["inventory_id"], test_id);
    assert_eq!(test_job["parameters"]["inventory_name"], "Testsysteme");
    assert_eq!(test_job["parameters"]["spec"]["limit"], "test");
    assert_eq!(test_job["parameters"]["spec"]["forks"], 5);
    assert_eq!(test_job["parameters"]["extra_vars"]["stage"], "template");
    assert_eq!(test_job["parameters"]["extra_vars"]["from"], "run");
    assert_eq!(prod_job["parameters"]["inventory_id"], prod_id);
    assert_eq!(prod_job["parameters"]["inventory_name"], "Produktion");
    assert_eq!(prod_job["parameters"]["spec"]["limit"], "prod");
    assert_eq!(prod_job["parameters"]["spec"]["job_type"], "run");
    assert!(prod_job["parameters"]["spec"].get("forks").is_none());
    assert_eq!(prod_job["parameters"]["extra_vars"]["stage"], "node");
    assert_eq!(prod_job["parameters"]["extra_vars"]["from"], "run");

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
    let unchanged = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == template_id)
        .expect("Vorlage bleibt erhalten");
    assert_eq!(unchanged["inventory_id"], test_id);
    assert_eq!(unchanged["spec"]["limit"], "test");
    assert_eq!(unchanged["spec"]["forks"], 5);
    assert_eq!(unchanged["extra_vars"]["stage"], "template");

    let run_id = run["id"].as_str().unwrap();
    let mut prod_node = None;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (status, live, _) = call(
            &app,
            "GET",
            &format!("/api/workflow-jobs/{run_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{live}");
        let node = live["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["node_id"] == "prod")
            .cloned();
        if node.as_ref().is_some_and(|item| item["job_id"].is_string()) {
            prod_node = node;
            break;
        }
    }
    let prod_node = prod_node.expect("prod node on the run");
    assert!(prod_node["job_id"].is_string(), "{prod_node}");
    assert!(prod_node.get("started_at").is_some(), "{prod_node}");
    assert!(prod_node.get("finished_at").is_some(), "{prod_node}");
    assert_eq!(prod_node["tool"], "ansible");
    assert_eq!(prod_node["job_name"], "patch-server");

    let _ = std::fs::remove_dir_all(&dir);
}

async fn shell_workflow(
    app: &axum::Router,
    cookie: &str,
    team: &str,
    name: &str,
    script: &str,
) -> String {
    let (status, template, _) = call(
        app,
        "POST",
        "/api/templates",
        Some(cookie),
        Some(team),
        Some(json!({
            "name": format!("{name} template"),
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": script}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();
    let (status, workflow, _) = call(
        app,
        "POST",
        "/api/workflows",
        Some(cookie),
        Some(team),
        Some(json!({
            "name": name,
            "description": "",
            "graph": {
                "nodes": [{"id": "one", "template_id": template_id, "name": "one"}],
                "edges": []
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    workflow["id"].as_str().unwrap().to_string()
}

fn process_group(job: &serde_json::Value) -> Option<String> {
    job["events"].as_array().and_then(|events| {
        events.iter().find_map(|event| {
            event["line"]
                .as_str()
                .and_then(|line| line.strip_prefix("Process group "))
                .and_then(|line| line.strip_suffix('.'))
                .map(str::to_string)
        })
    })
}

async fn wait_for_running_node_job(
    app: &axum::Router,
    cookie: &str,
    team: &str,
    run_id: &str,
) -> (String, String) {
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (status, live, _) = call(
            app,
            "GET",
            &format!("/api/workflow-jobs/{run_id}"),
            Some(cookie),
            Some(team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{live}");
        let Some(job_id) = live["nodes"][0]["job_id"].as_str() else {
            continue;
        };
        let (status, job, _) = call(
            app,
            "GET",
            &format!("/api/jobs/{job_id}"),
            Some(cookie),
            Some(team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{job}");
        if job["status"] != "running" {
            continue;
        }
        if let Some(pid) = process_group(&job) {
            return (job_id.to_string(), pid);
        }
    }
    panic!("the workflow node process did not start");
}

async fn wait_for_pending_node_job(
    app: &axum::Router,
    cookie: &str,
    team: &str,
    run_id: &str,
) -> String {
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (status, live, _) = call(
            app,
            "GET",
            &format!("/api/workflow-jobs/{run_id}"),
            Some(cookie),
            Some(team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{live}");
        let Some(job_id) = live["nodes"][0]["job_id"].as_str() else {
            continue;
        };
        let (status, job, _) = call(
            app,
            "GET",
            &format!("/api/jobs/{job_id}"),
            Some(cookie),
            Some(team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{job}");
        if job["status"] == "pending" {
            return job_id.to_string();
        }
    }
    panic!("the workflow node job did not stay queued");
}

async fn wait_for_process(app: &axum::Router, cookie: &str, team: &str, job_id: &str) -> String {
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (status, job, _) = call(
            app,
            "GET",
            &format!("/api/jobs/{job_id}"),
            Some(cookie),
            Some(team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{job}");
        if let Some(pid) = process_group(&job) {
            return pid;
        }
    }
    panic!("job {job_id} did not start a process");
}

async fn assert_process_gone(pid: &str) {
    let proc = std::path::PathBuf::from(format!("/proc/{pid}"));
    for _ in 0..40 {
        if !proc.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("process {pid} is still running");
}

async fn wait_for_canceled_job(app: &axum::Router, cookie: &str, team: &str, job_id: &str) {
    for _ in 0..40 {
        let (status, child, _) = call(
            app,
            "GET",
            &format!("/api/jobs/{job_id}"),
            Some(cookie),
            Some(team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{child}");
        if child["status"] == "canceled" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("job {job_id} stayed open");
}

async fn open_jobs_for_run(harness: &TestApp, run_id: &str) -> i64 {
    harness
        .sql_i64(&format!(
            "SELECT COUNT(*) FROM jobs
             WHERE workflow_job_id = '{run_id}'
               AND status IN ('pending', 'running')"
        ))
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_workflow_run_can_be_canceled() {
    let harness = TestApp::boot("workflow-cancel", Options::default());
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
    let workflow_id = shell_workflow(&app, &cookie, &team, "Workflow sleeper", "sleep 30\n").await;

    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();

    let mut job_id = None;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (status, live, _) = call(
            &app,
            "GET",
            &format!("/api/workflow-jobs/{run_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{live}");
        job_id = live["nodes"][0]["job_id"].as_str().map(str::to_string);
        if job_id.is_some() {
            break;
        }
    }
    let job_id = job_id.expect("the workflow did not start its node job");

    let (status, denied, _) = call(
        &app,
        "POST",
        &format!("/api/workflow-jobs/{run_id}/relaunch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{denied}");
    assert_eq!(
        denied["error"],
        "only_a_finished_workflow_run_can_be_relaunched"
    );

    let (status, canceled, _) = call(
        &app,
        "POST",
        &format!("/api/workflow-jobs/{run_id}/cancel"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled");

    let (status, child, _) = call(
        &app,
        "GET",
        &format!("/api/jobs/{job_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{child}");
    assert_eq!(child["status"], "canceled", "{child}");

    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, settled, _) = call(
        &app,
        "GET",
        &format!("/api/workflow-jobs/{run_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settled}");
    assert_eq!(settled["status"], "canceled", "{settled}");
    for node in settled["nodes"].as_array().expect("nodes") {
        let phase = node["phase"].as_str().unwrap_or_default();
        assert!(!matches!(phase, "running" | "pending"), "{settled}");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "test-helpers")]
#[tokio::test(flavor = "multi_thread")]
async fn a_workflow_run_waits_for_a_node_job_past_the_poll_limit() {
    let harness = TestApp::boot("workflow-long-node", Options::default());
    harness
        .state
        .set_workflow_poll_for_test(Duration::from_millis(10), 3);
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;
    let workflow_id = shell_workflow(&app, &cookie, &team, "Workflow slow node", "sleep 1\n").await;

    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();

    tokio::time::sleep(Duration::from_millis(250)).await;
    let (status, live, _) = call(
        &app,
        "GET",
        &format!("/api/workflow-jobs/{run_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{live}");
    assert_eq!(live["status"], "running", "{live}");
    assert_eq!(live["nodes"][0]["phase"], "running", "{live}");

    let mut finished = None;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (status, body, _) = call(
            &app,
            "GET",
            &format!("/api/workflow-jobs/{run_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if matches!(
            body["status"].as_str(),
            Some("successful" | "failed" | "canceled")
        ) {
            finished = Some(body);
            break;
        }
    }
    let finished = finished.expect("workflow run did not finish");
    assert_eq!(finished["status"], "successful", "{finished}");
    assert_eq!(finished["nodes"][0]["phase"], "successful", "{finished}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workflow_cancel_keeps_going_past_a_finished_node() {
    let harness = TestApp::boot("workflow-cancel-finished-node", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();
    let (cookie, team) = harness.sign_in().await;

    let mut template_ids = Vec::new();
    for (name, script) in [("Fast", "true"), ("Slow", "sleep 30")] {
        let (status, template, _) = call(
            &app,
            "POST",
            "/api/templates",
            Some(&cookie),
            Some(&team),
            Some(json!({
                "name": name,
                "tool": "shell",
                "entrypoint": "",
                "spec": {"script": script}
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{template}");
        template_ids.push(template["id"].as_str().unwrap().to_string());
    }

    let (status, workflow, _) = call(
        &app,
        "POST",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Workflow finished node",
            "description": "",
            "graph": {
                "nodes": [
                    {"id": "fast", "template_id": template_ids[0], "name": "fast"},
                    {"id": "slow", "template_id": template_ids[1], "name": "slow"}
                ],
                "edges": []
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    let workflow_id = workflow["id"].as_str().unwrap().to_string();

    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();

    let mut job_ids = std::collections::BTreeMap::new();
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (status, live, _) = call(
            &app,
            "GET",
            &format!("/api/workflow-jobs/{run_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{live}");
        job_ids.clear();
        for node in live["nodes"].as_array().expect("nodes") {
            if let Some(job_id) = node["job_id"].as_str() {
                job_ids.insert(
                    node["node_id"].as_str().unwrap().to_string(),
                    job_id.to_string(),
                );
            }
        }
        if job_ids.contains_key("fast") && job_ids.contains_key("slow") {
            break;
        }
    }
    let fast_id = job_ids.get("fast").expect("fast node job").clone();
    let slow_id = job_ids.get("slow").expect("slow node job").clone();
    let fast = wait_for_job(&app, &cookie, &team, &fast_id).await;
    assert_eq!(fast["status"], "successful", "{fast}");
    let mut slow = serde_json::Value::Null;
    for _ in 0..40 {
        let (status, current, _) = call(
            &app,
            "GET",
            &format!("/api/jobs/{slow_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{current}");
        slow = current;
        if slow["status"] == "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(slow["status"], "running", "{slow}");

    let (status, canceled, _) = call(
        &app,
        "POST",
        &format!("/api/workflow-jobs/{run_id}/cancel"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled", "{canceled}");

    let (status, child, _) = call(
        &app,
        "GET",
        &format!("/api/jobs/{slow_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{child}");
    assert_eq!(child["status"], "canceled", "{child}");

    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, settled, _) = call(
        &app,
        "GET",
        &format!("/api/workflow-jobs/{run_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settled}");
    assert_eq!(settled["status"], "canceled", "{settled}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_workflow_run_can_be_listed_and_relaunched() {
    let harness = TestApp::boot("workflow-relaunch", Options::default());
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
    let workflow_id =
        shell_workflow(&app, &cookie, &team, "Workflow echo", "echo workflow-ok\n").await;

    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();
    let finished = wait_for_workflow(&app, &cookie, &team, &run_id).await;
    assert_eq!(finished["status"], "successful", "{finished}");

    let (status, listed, _) = call(
        &app,
        "GET",
        &format!("/api/workflow-jobs?workflow_id={workflow_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let items = listed.as_array().expect("run list");
    assert!(items.iter().any(|item| item["id"] == run_id), "{listed}");
    assert_eq!(items[0]["trigger"], "manual", "{listed}");

    let (status, copy, _) = call(
        &app,
        "POST",
        &format!("/api/workflow-jobs/{run_id}/relaunch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{copy}");
    assert_ne!(copy["id"], finished["id"]);
    assert_eq!(copy["trigger"], "relaunch");
    let copy_id = copy["id"].as_str().unwrap().to_string();

    let (status, listed, _) = call(
        &app,
        "GET",
        &format!("/api/workflow-jobs?workflow_id={workflow_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed.as_array().map(Vec::len), Some(2), "{listed}");

    let copy = wait_for_workflow(&app, &cookie, &team, &copy_id).await;
    assert_eq!(copy["status"], "successful", "{copy}");

    let (status, workflow, _) = call(
        &app,
        "GET",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{workflow}");
    assert_eq!(workflow["last_run_status"], "successful", "{workflow}");
    assert!(workflow["last_run_id"].is_string(), "{workflow}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stale_workflow_save_is_rejected_and_keeps_the_first_writer() {
    let harness = TestApp::boot("workflow-conflict", Options::default());
    let app = harness.app.clone();
    let dir = harness.dir.clone();

    let (status, me, cookie) = call(
        &app,
        "POST",
        "/api/v1/login",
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
        "/api/v1/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Conflict shell",
            "description": "",
            "tool": "shell",
            "no_environment": true,
            "spec": {"script": ":"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();

    let graph = |name: &str| {
        json!({
            "nodes": [{"id": "one", "template_id": template_id, "name": name}],
            "edges": []
        })
    };
    let (status, created, _) = call(
        &app,
        "POST",
        "/api/v1/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({"name": "Conflict workflow", "description": "", "graph": graph("First")})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let workflow_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["version"], 1, "{created}");

    let (status, first, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Conflict workflow",
            "description": "",
            "graph": graph("First"),
            "version": 1
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["version"], 2, "{first}");

    let (status, stale, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Conflict workflow 2",
            "description": "",
            "graph": graph("Second"),
            "version": 1
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{stale}");
    assert_eq!(stale["error"], "workflow_changed");
    assert_eq!(stale["vars"]["version"], "2", "{stale}");

    let (status, kept, _) = call(
        &app,
        "GET",
        &format!("/api/v1/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["version"], 2, "{kept}");
    assert_eq!(kept["name"], "Conflict workflow", "{kept}");
    assert_eq!(kept["graph"]["nodes"][0]["name"], "First", "{kept}");

    let (status, second, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Conflict workflow 2",
            "description": "",
            "graph": graph("Second"),
            "version": 2
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["version"], 3, "{second}");
    assert_eq!(second["graph"]["nodes"][0]["name"], "Second", "{second}");

    let (status, listed, _) = call(
        &app,
        "GET",
        "/api/v1/workflows",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let item = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == workflow_id)
        .expect("workflow in list");
    assert_eq!(item["version"], 3, "{listed}");

    let (status, legacy, _) = call(
        &app,
        "PUT",
        &format!("/api/v1/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Conflict workflow 3",
            "description": "",
            "graph": graph("Third")
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{legacy}");
    assert_eq!(legacy["version"], 4, "{legacy}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "test-helpers")]
async fn assert_workflow_status_writes_skip_terminal_runs(harness: &TestApp) {
    let team = harness
        .sql_text("SELECT id FROM teams ORDER BY id LIMIT 1")
        .await
        .remove(0);
    harness
        .execute_sql(&format!(
            "INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at
             ) VALUES
                ('sticky-canceled', NULL, '{team}', 'Canceled', 'canceled', '{{}}', 'admin',
                 'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:01:00Z'),
                ('sticky-successful', NULL, '{team}', 'Successful', 'successful', '{{}}',
                 'admin', 'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:02:00Z'),
                ('sticky-failed', NULL, '{team}', 'Failed', 'failed', '{{}}', 'admin',
                 'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:03:00Z'),
                ('sticky-running', NULL, '{team}', 'Running', 'running', '{{}}', 'admin',
                 'manual', '2026-01-01T00:00:00Z', NULL)"
        ))
        .await;
    for (id, status, finished_at) in [
        ("sticky-canceled", "canceled", "2026-01-01T00:01:00Z"),
        ("sticky-successful", "successful", "2026-01-01T00:02:00Z"),
        ("sticky-failed", "failed", "2026-01-01T00:03:00Z"),
    ] {
        assert!(
            !harness
                .state
                .set_workflow_status_for_test(id, "successful", true)
                .expect("workflow status"),
            "{id} accepted a terminal write"
        );
        assert_eq!(
            harness
                .sql_text(&format!(
                    "SELECT status || '|' || COALESCE(finished_at, '')
                     FROM workflow_jobs WHERE id = '{id}'"
                ))
                .await,
            vec![format!("{status}|{finished_at}")],
            "{id} changed"
        );
    }
    assert!(
        harness
            .state
            .set_workflow_status_for_test("sticky-running", "successful", true)
            .expect("workflow status"),
        "a running run rejected the settle write"
    );
    assert_eq!(
        harness
            .sql_text(
                "SELECT status FROM workflow_jobs
                 WHERE id = 'sticky-running' AND finished_at IS NOT NULL"
            )
            .await,
        vec!["successful".to_string()]
    );
}

#[cfg(feature = "test-helpers")]
#[tokio::test(flavor = "multi_thread")]
async fn workflow_status_writes_skip_terminal_runs() {
    let harness = TestApp::boot("wf-terminal", Options::default());
    assert_workflow_status_writes_skip_terminal_runs(&harness).await;
    drop(harness);
    if let Some(harness) = TestApp::boot_postgres("wf-terminal-pg", Options::default()).await {
        assert_workflow_status_writes_skip_terminal_runs(&harness).await;
    }
}

async fn assert_delete_cancels_a_running_node_job(harness: &TestApp) {
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;
    let workflow_id = shell_workflow(
        &app,
        &cookie,
        &team,
        "Workflow delete sleeper",
        "sleep 30\n",
    )
    .await;

    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();
    let (job_id, pid) = wait_for_running_node_job(&app, &cookie, &team, &run_id).await;
    assert!(
        std::path::Path::new(&format!("/proc/{pid}")).exists(),
        "process {pid} was gone before the delete"
    );

    let (status, body, _) = call(
        &app,
        "DELETE",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    wait_for_canceled_job(&app, &cookie, &team, &job_id).await;
    assert_process_gone(&pid).await;
    assert_eq!(open_jobs_for_run(harness, &run_id).await, 0);

    let (status, _) = {
        let (status, body, _) = call(
            &app,
            "GET",
            &format!("/api/workflows/{workflow_id}"),
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        (status, body)
    };
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_workflow_cancels_a_running_node_job() {
    let harness = TestApp::boot("wf-delete-cancel", Options::default());
    assert_delete_cancels_a_running_node_job(&harness).await;
    drop(harness);
    if let Some(harness) = TestApp::boot_postgres("wf-delete-cancel-pg", Options::default()).await {
        assert_delete_cancels_a_running_node_job(&harness).await;
    }
}

async fn assert_drive_cancels_when_the_run_is_gone(harness: &TestApp) {
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;
    let workflow_id =
        shell_workflow(&app, &cookie, &team, "Workflow missing run", "sleep 30\n").await;

    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();
    let (job_id, pid) = wait_for_running_node_job(&app, &cookie, &team, &run_id).await;
    assert!(
        std::path::Path::new(&format!("/proc/{pid}")).exists(),
        "process {pid} was gone before the run disappeared"
    );

    harness
        .execute_sql(&format!(
            "DELETE FROM workflow_nodes WHERE workflow_job_id = '{run_id}';
             DELETE FROM workflow_jobs WHERE id = '{run_id}';"
        ))
        .await;

    wait_for_canceled_job(&app, &cookie, &team, &job_id).await;
    assert_process_gone(&pid).await;
    assert_eq!(open_jobs_for_run(harness, &run_id).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn drive_cancels_node_jobs_when_the_run_is_gone() {
    let harness = TestApp::boot("wf-missing-run", Options::default());
    assert_drive_cancels_when_the_run_is_gone(&harness).await;
    drop(harness);
    if let Some(harness) = TestApp::boot_postgres("wf-missing-run-pg", Options::default()).await {
        assert_drive_cancels_when_the_run_is_gone(&harness).await;
    }
}

async fn assert_hook_still_blocks_workflow_delete(harness: &TestApp) {
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;
    let workflow_id =
        shell_workflow(&app, &cookie, &team, "Workflow hook sleeper", "sleep 30\n").await;

    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();
    let (job_id, _) = wait_for_running_node_job(&app, &cookie, &team, &run_id).await;

    let (status, hook, _) = call(
        &app,
        "POST",
        "/api/hooks",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Keeps workflow",
            "match_alertname": "DiskSpaceLow",
            "workflow_id": workflow_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{hook}");

    let (status, refused, _) = call(
        &app,
        "DELETE",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "workflow_is_in_use");

    let (status, child, _) = call(
        &app,
        "GET",
        &format!("/api/jobs/{job_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{child}");
    assert_eq!(child["status"], "running", "{child}");

    let (status, _, _) = call(
        &app,
        "POST",
        &format!("/api/workflow-jobs/{run_id}/cancel"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_still_blocks_deleting_a_workflow_with_a_running_job() {
    let harness = TestApp::boot("wf-delete-hook", Options::default());
    assert_hook_still_blocks_workflow_delete(&harness).await;
    drop(harness);
    if let Some(harness) = TestApp::boot_postgres("wf-delete-hook-pg", Options::default()).await {
        assert_hook_still_blocks_workflow_delete(&harness).await;
    }
}

async fn wait_for_job_status(
    app: &axum::Router,
    cookie: &str,
    team: &str,
    job_id: &str,
    wanted: &str,
) {
    for _ in 0..40 {
        let (status, job, _) = call(
            app,
            "GET",
            &format!("/api/jobs/{job_id}"),
            Some(cookie),
            Some(team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{job}");
        if job["status"] == wanted {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("job {job_id} did not become {wanted}");
}

async fn assert_delete_cancels_a_queued_node_job(harness: &TestApp) {
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;
    let (status, blocker, _) = call(
        &app,
        "POST",
        "/api/templates",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Queue blocker",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "sleep 30\n"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{blocker}");
    let blocker_id = blocker["id"].as_str().unwrap().to_string();
    let (status, launched, _) = call(
        &app,
        "POST",
        &format!("/api/templates/{blocker_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{launched}");
    let blocker_job = launched["id"].as_str().unwrap().to_string();
    wait_for_job_status(&app, &cookie, &team, &blocker_job, "running").await;

    let workflow_id = shell_workflow(
        &app,
        &cookie,
        &team,
        "Workflow queued sleeper",
        "sleep 30\n",
    )
    .await;
    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();
    let job_id = wait_for_pending_node_job(&app, &cookie, &team, &run_id).await;

    let (status, body, _) = call(
        &app,
        "DELETE",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    wait_for_canceled_job(&app, &cookie, &team, &job_id).await;
    assert_eq!(open_jobs_for_run(harness, &run_id).await, 0);

    let (status, _, _) = call(
        &app,
        "POST",
        &format!("/api/jobs/{blocker_job}/cancel"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

fn queue_limit() -> Options {
    Options {
        max_concurrent_jobs: 1,
        max_concurrent_jobs_per_team: 1,
        ..Options::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_workflow_cancels_a_queued_node_job() {
    let harness = TestApp::boot("wf-delete-queued", queue_limit());
    assert_delete_cancels_a_queued_node_job(&harness).await;
    drop(harness);
    if let Some(harness) = TestApp::boot_postgres("wf-delete-queued-pg", queue_limit()).await {
        assert_delete_cancels_a_queued_node_job(&harness).await;
    }
}

async fn workflow_template_id(
    app: &axum::Router,
    cookie: &str,
    team: &str,
    workflow_id: &str,
) -> String {
    let (status, workflow, _) = call(
        app,
        "GET",
        &format!("/api/workflows/{workflow_id}"),
        Some(cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{workflow}");
    workflow["graph"]["nodes"][0]["template_id"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn change_template_script(
    app: &axum::Router,
    cookie: &str,
    team: &str,
    template_id: &str,
    script: &str,
) {
    let (status, template, _) = call(
        app,
        "GET",
        &format!("/api/templates/{template_id}"),
        Some(cookie),
        Some(team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{template}");
    let (status, saved, _) = call(
        app,
        "PUT",
        &format!("/api/templates/{template_id}"),
        Some(cookie),
        Some(team),
        Some(json!({
            "name": template["name"],
            "tool": template["tool"],
            "entrypoint": template["entrypoint"],
            "spec": {"script": script}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
}

async fn wait_for_finished_run(app: &axum::Router, cookie: &str, team: &str, run_id: &str) {
    for _ in 0..80 {
        let (status, run, _) = call(
            app,
            "GET",
            &format!("/api/workflow-jobs/{run_id}"),
            Some(cookie),
            Some(team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{run}");
        if matches!(
            run["status"].as_str(),
            Some("successful" | "failed" | "canceled")
        ) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("workflow run {run_id} did not finish");
}

async fn assert_delete_cancels_a_relaunch_of_a_finished_run(harness: &TestApp) {
    let app = harness.app.clone();
    let (cookie, team) = harness.sign_in().await;
    let workflow_id = shell_workflow(
        &app,
        &cookie,
        &team,
        "Workflow relaunch sleeper",
        "sleep 30\n",
    )
    .await;
    let template_id = workflow_template_id(&app, &cookie, &team, &workflow_id).await;

    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({"extra_vars": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();
    let (job_id, _) = wait_for_running_node_job(&app, &cookie, &team, &run_id).await;

    let (status, canceled, _) = call(
        &app,
        "POST",
        &format!("/api/jobs/{job_id}/cancel"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    wait_for_finished_run(&app, &cookie, &team, &run_id).await;

    change_template_script(&app, &cookie, &team, &template_id, "echo changed\n").await;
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
    assert_eq!(copy["workflow_job_id"], run_id, "{copy}");
    let copy_id = copy["id"].as_str().unwrap().to_string();
    let pid = wait_for_process(&app, &cookie, &team, &copy_id).await;
    assert!(
        std::path::Path::new(&format!("/proc/{pid}")).exists(),
        "process {pid} was gone before the delete"
    );

    let (status, body, _) = call(
        &app,
        "DELETE",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    wait_for_canceled_job(&app, &cookie, &team, &copy_id).await;
    assert_process_gone(&pid).await;
    assert_eq!(open_jobs_for_run(harness, &run_id).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_workflow_cancels_a_relaunch_of_a_finished_run() {
    let harness = TestApp::boot("wf-delete-relaunch", Options::default());
    assert_delete_cancels_a_relaunch_of_a_finished_run(&harness).await;
    drop(harness);
    if let Some(harness) = TestApp::boot_postgres("wf-delete-relaunch-pg", Options::default()).await
    {
        assert_delete_cancels_a_relaunch_of_a_finished_run(&harness).await;
    }
}

async fn login_admin(app: &axum::Router) -> (String, String) {
    let (status, me, cookie) = call(
        app,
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
    (cookie, team)
}

async fn shell_template(
    app: &axum::Router,
    cookie: &str,
    team: &str,
    name: &str,
    script: &str,
) -> String {
    let (status, template, _) = call(
        app,
        "POST",
        "/api/templates",
        Some(cookie),
        Some(team),
        Some(json!({
            "name": name,
            "tool": "shell",
            "no_environment": true,
            "spec": {"script": script}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    template["id"].as_str().unwrap().to_string()
}

fn two_node_graph(first: &str, second: &str) -> serde_json::Value {
    json!({
        "nodes": [
            {"id": "a", "template_id": first, "name": "A"},
            {"id": "b", "template_id": second, "name": "B"}
        ],
        "edges": [{"from": "a", "to": "b", "when": "success"}]
    })
}

fn three_node_graph(first: &str, second: &str, third: &str) -> serde_json::Value {
    json!({
        "nodes": [
            {"id": "a", "template_id": first, "name": "A"},
            {"id": "b", "template_id": second, "name": "B"},
            {"id": "c", "template_id": third, "name": "C"}
        ],
        "edges": [
            {"from": "a", "to": "b", "when": "success"},
            {"from": "b", "to": "c", "when": "success"}
        ]
    })
}

async fn wait_until_node_running(
    app: &axum::Router,
    cookie: &str,
    team: &str,
    run_id: &str,
    node_id: &str,
) {
    for _ in 0..80 {
        let (status, body, _) = call(
            app,
            "GET",
            &format!("/api/workflow-jobs/{run_id}"),
            Some(cookie),
            Some(team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let running = body["nodes"].as_array().into_iter().flatten().any(|node| {
            node["node_id"] == node_id
                && matches!(node["phase"].as_str(), Some("running" | "pending"))
        });
        if running
            || matches!(
                body["status"].as_str(),
                Some("successful" | "failed" | "canceled")
            )
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("node {node_id} of run {run_id} did not start");
}

async fn wait_for_run(
    app: &axum::Router,
    cookie: &str,
    team: &str,
    run_id: &str,
) -> serde_json::Value {
    for _ in 0..80 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let (status, body, _) = call(
            app,
            "GET",
            &format!("/api/workflow-jobs/{run_id}"),
            Some(cookie),
            Some(team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if matches!(
            body["status"].as_str(),
            Some("successful" | "failed" | "canceled")
        ) {
            return body;
        }
    }
    panic!("workflow job {run_id} did not finish");
}

async fn assert_run_keeps_launch_graph(harness: &TestApp) {
    let app = harness.app.clone();
    let (cookie, team) = login_admin(&app).await;
    let slow = shell_template(&app, &cookie, &team, "Snap A", "sleep 2\necho a\n").await;
    let fast = shell_template(&app, &cookie, &team, "Snap B", "echo b\n").await;
    let extra = shell_template(&app, &cookie, &team, "Snap C", "echo c\n").await;
    let original = two_node_graph(&slow, &fast);

    let (status, workflow, _) = call(
        &app,
        "POST",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Snapshot run",
            "description": "",
            "graph": original
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    let workflow_id = workflow["id"].as_str().unwrap().to_string();
    let launched_graph = workflow["graph"].clone();

    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();
    assert_eq!(run["graph"], launched_graph, "{run}");

    wait_until_node_running(&app, &cookie, &team, &run_id, "a").await;
    let (status, saved, _) = call(
        &app,
        "PUT",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Snapshot run",
            "description": "",
            "graph": three_node_graph(&slow, &fast, &extra),
            "version": workflow["version"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");

    let (status, during, _) = call(
        &app,
        "GET",
        &format!("/api/workflow-jobs/{run_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{during}");
    assert_eq!(during["graph"], launched_graph, "{during}");

    let finished = wait_for_run(&app, &cookie, &team, &run_id).await;
    assert_eq!(finished["status"], "successful", "{finished}");
    assert_eq!(finished["graph"], launched_graph, "{finished}");
    let node_ids: Vec<&str> = finished["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|node| node["node_id"].as_str())
        .collect();
    assert_eq!(node_ids, vec!["a", "b"], "{finished}");
    assert!(
        finished["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|node| node["node_id"] != "c"),
        "{finished}"
    );
    let extra_jobs = harness
        .sql_i64(&format!(
            "SELECT COUNT(*) FROM jobs WHERE template_id = '{extra}'"
        ))
        .await;
    assert_eq!(extra_jobs, 0);
}

async fn assert_relaunch_uses_current_graph(harness: &TestApp) {
    let app = harness.app.clone();
    let (cookie, team) = login_admin(&app).await;
    let first = shell_template(&app, &cookie, &team, "Relaunch A", "echo a\n").await;
    let second = shell_template(&app, &cookie, &team, "Relaunch B", "echo b\n").await;
    let extra = shell_template(&app, &cookie, &team, "Relaunch C", "echo c\n").await;

    let (status, workflow, _) = call(
        &app,
        "POST",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Relaunch graph",
            "description": "",
            "graph": two_node_graph(&first, &second)
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    let workflow_id = workflow["id"].as_str().unwrap().to_string();
    let original = workflow["graph"].clone();

    let (status, run, _) = call(
        &app,
        "POST",
        &format!("/api/workflows/{workflow_id}/launch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().unwrap().to_string();
    let finished = wait_for_run(&app, &cookie, &team, &run_id).await;
    assert_eq!(finished["status"], "successful", "{finished}");
    assert_eq!(finished["graph"], original, "{finished}");

    let (status, saved, _) = call(
        &app,
        "PUT",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Relaunch graph",
            "description": "",
            "graph": three_node_graph(&first, &second, &extra),
            "version": workflow["version"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let current = saved["graph"].clone();

    let (status, relaunched, _) = call(
        &app,
        "POST",
        &format!("/api/workflow-jobs/{run_id}/relaunch"),
        Some(&cookie),
        Some(&team),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{relaunched}");
    assert_eq!(relaunched["graph"], current, "{relaunched}");
    let copy_id = relaunched["id"].as_str().unwrap().to_string();
    let copy = wait_for_run(&app, &cookie, &team, &copy_id).await;
    assert_eq!(copy["status"], "successful", "{copy}");
    assert_eq!(copy["graph"], current, "{copy}");
    let copy_nodes: Vec<&str> = copy["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|node| node["node_id"].as_str())
        .collect();
    assert_eq!(copy_nodes, vec!["a", "b", "c"], "{copy}");

    let (status, original_run, _) = call(
        &app,
        "GET",
        &format!("/api/workflow-jobs/{run_id}"),
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{original_run}");
    assert_eq!(original_run["graph"], original, "{original_run}");
}

#[cfg(feature = "test-helpers")]
async fn assert_missing_node_row_is_inserted(harness: &TestApp) {
    let team = harness
        .sql_text("SELECT id FROM teams ORDER BY id LIMIT 1")
        .await
        .remove(0);
    harness
        .execute_sql(&format!(
            "INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at, graph
             ) VALUES (
                'missing-node-run', NULL, '{team}', 'Missing', 'successful', '{{}}', 'admin',
                'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:01:00Z', '{{}}'
             )"
        ))
        .await;
    harness
        .state
        .set_workflow_node_for_test("missing-node-run", "ghost", "failed", None)
        .expect("missing node row");
    assert_eq!(
        harness
            .sql_text(
                "SELECT phase FROM workflow_nodes
                 WHERE workflow_job_id = 'missing-node-run' AND node_id = 'ghost'"
            )
            .await,
        vec!["failed".to_string()]
    );
}

async fn assert_legacy_run_without_snapshot_loads(harness: &TestApp) {
    let app = harness.app.clone();
    let (cookie, team) = login_admin(&app).await;
    let first = shell_template(&app, &cookie, &team, "Legacy A", "echo a\n").await;
    let second = shell_template(&app, &cookie, &team, "Legacy B", "echo b\n").await;
    let (status, workflow, _) = call(
        &app,
        "POST",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Legacy snapshot",
            "description": "",
            "graph": two_node_graph(&first, &second)
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    let workflow_id = workflow["id"].as_str().unwrap().to_string();
    harness
        .execute_sql(&format!(
            "INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at, graph
             ) VALUES (
                'legacy-run', '{workflow_id}', '{team}', 'Legacy snapshot', 'successful', '{{}}',
                'admin', 'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:01:00Z', '{{}}'
             );
             INSERT INTO workflow_nodes (workflow_job_id, node_id, phase, job_id)
             VALUES ('legacy-run', 'a', 'successful', NULL), ('legacy-run', 'b', 'successful', NULL);"
        ))
        .await;
    let (status, run, _) = call(
        &app,
        "GET",
        "/api/workflow-jobs/legacy-run",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["graph"], workflow["graph"], "{run}");
}

async fn insert_empty_snapshot_run(harness: &TestApp, workflow_id: &str, team: &str) {
    harness
        .execute_sql(&format!(
            "INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at, graph
             ) VALUES (
                'empty-snapshot-run', '{workflow_id}', '{team}', 'Empty snapshot', 'successful',
                '{{}}', 'admin', 'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:01:00Z',
                '{{\"nodes\":[],\"edges\":[]}}'
             )"
        ))
        .await;
}

async fn assert_empty_stored_graph_stays_empty(harness: &TestApp) {
    let app = harness.app.clone();
    let (cookie, team) = login_admin(&app).await;
    let first = shell_template(&app, &cookie, &team, "Empty A", "echo a\n").await;
    let second = shell_template(&app, &cookie, &team, "Empty B", "echo b\n").await;
    let (status, workflow, _) = call(
        &app,
        "POST",
        "/api/workflows",
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Empty snapshot",
            "description": "",
            "graph": {"nodes": [], "edges": []}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    let workflow_id = workflow["id"].as_str().unwrap().to_string();
    let version = workflow["version"].as_u64().unwrap();
    insert_empty_snapshot_run(harness, &workflow_id, &team).await;
    let (status, updated, _) = call(
        &app,
        "PUT",
        &format!("/api/workflows/{workflow_id}"),
        Some(&cookie),
        Some(&team),
        Some(json!({
            "name": "Empty snapshot",
            "description": "",
            "graph": two_node_graph(&first, &second),
            "version": version
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    let (status, run, _) = call(
        &app,
        "GET",
        "/api/workflow-jobs/empty-snapshot-run",
        Some(&cookie),
        Some(&team),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["graph"]["nodes"], json!([]), "{run}");
    assert_eq!(run["graph"]["edges"], json!([]), "{run}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workflow_run_keeps_the_graph_it_started_with() {
    let harness = TestApp::boot("wf-snapshot", Options::default());
    assert_run_keeps_launch_graph(&harness).await;
    drop(harness);
    if let Some(harness) = TestApp::boot_postgres("wf-snapshot-pg", Options::default()).await {
        assert_run_keeps_launch_graph(&harness).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workflow_relaunch_uses_the_current_graph() {
    let harness = TestApp::boot("wf-relaunch-graph", Options::default());
    assert_relaunch_uses_current_graph(&harness).await;
    drop(harness);
    if let Some(harness) = TestApp::boot_postgres("wf-relaunch-graph-pg", Options::default()).await
    {
        assert_relaunch_uses_current_graph(&harness).await;
    }
}

#[cfg(feature = "test-helpers")]
#[tokio::test(flavor = "multi_thread")]
async fn set_workflow_node_inserts_a_missing_row() {
    let harness = TestApp::boot("wf-missing-node", Options::default());
    assert_missing_node_row_is_inserted(&harness).await;
    drop(harness);
    if let Some(harness) = TestApp::boot_postgres("wf-missing-node-pg", Options::default()).await {
        assert_missing_node_row_is_inserted(&harness).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_legacy_workflow_run_without_a_snapshot_still_loads() {
    let harness = TestApp::boot("wf-legacy-graph", Options::default());
    assert_legacy_run_without_snapshot_loads(&harness).await;
    drop(harness);
    if let Some(harness) = TestApp::boot_postgres("wf-legacy-graph-pg", Options::default()).await {
        assert_legacy_run_without_snapshot_loads(&harness).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_stored_run_graph_stays_empty_after_a_later_save() {
    let harness = TestApp::boot("wf-empty-snapshot", Options::default());
    assert_empty_stored_graph_stays_empty(&harness).await;
    drop(harness);
    if let Some(harness) = TestApp::boot_postgres("wf-empty-snapshot-pg", Options::default()).await
    {
        assert_empty_stored_graph_stays_empty(&harness).await;
    }
}
