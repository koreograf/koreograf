use std::time::Duration;

use axum::http::StatusCode;
use base64::Engine as _;
use serde_json::json;

use crate::common::*;

fn decoded_body(message: &str) -> String {
    let (_, body) = message.split_once("\r\n\r\n").expect("mail body");
    let compact: String = body
        .chars()
        .filter(|ch| *ch != '\r' && *ch != '\n')
        .collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .expect("base64 body");
    String::from_utf8(bytes).expect("utf8 body")
}

async fn delivery_rows(harness: &TestApp, team: &str) -> Vec<serde_json::Value> {
    let (cookie, _) = harness.sign_in().await;
    let (status, rows) = harness
        .call(
            "GET",
            "/api/mail/deliveries",
            Some(&cookie),
            Some(team),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    rows.as_array().cloned().unwrap_or_default()
}

async fn wait_for_delivery(
    harness: &TestApp,
    team: &str,
    kind: &str,
    status: &str,
) -> serde_json::Value {
    for _ in 0..80 {
        let rows = delivery_rows(harness, team).await;
        if let Some(row) = rows
            .iter()
            .find(|row| row["kind"] == kind && row["status"] == status)
        {
            return row.clone();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("delivery {kind}/{status} did not appear");
}

async fn shell_template(
    harness: &TestApp,
    cookie: &str,
    team: &str,
    body: serde_json::Value,
) -> String {
    let (status, created) = harness
        .call(
            "POST",
            "/api/templates",
            Some(cookie),
            Some(team),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    created["id"].as_str().expect("template id").to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_job_sends_one_mail_and_a_successful_job_does_not() {
    let fake = FakeSmtp::start().await;
    let harness = TestApp::boot(
        "mail-job-events",
        Options {
            smtp: Some(fake.smtp_config()),
            ..Options::default()
        },
    );
    let (cookie, team) = harness.sign_in().await;
    let failing = shell_template(
        &harness,
        &cookie,
        &team,
        json!({
            "name": "Failing template",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "echo secret-job-output; exit 1"},
            "extra_vars": {"secret_var": "do-not-mail-me"},
            "notify_recipients": ["ops@example.test"]
        }),
    )
    .await;
    let finished = launch_and_wait(&harness.app, &cookie, &team, &failing).await;
    assert_eq!(finished["status"], "failed", "{finished}");
    let job_id = finished["id"].as_str().expect("job id");
    let row = wait_for_delivery(&harness, &team, "job", "sent").await;
    assert_eq!(row["template_name"], "Failing template");
    assert_eq!(row["recipients"], json!(["ops@example.test"]));
    assert_eq!(row["target_id"], job_id);
    assert_eq!(row["error"], "");
    let messages = fake.messages();
    assert_eq!(messages.len(), 1, "{messages:?}");
    let body = decoded_body(&messages[0]);
    assert!(body.contains("Template: Failing template"), "{body}");
    assert!(body.contains(&format!("Job ID: {job_id}")), "{body}");
    assert!(body.contains("Result: failed"), "{body}");
    assert!(body.contains("Start: "), "{body}");
    assert!(body.contains("Duration: "), "{body}");
    assert!(
        body.contains(&format!("/#/jobs/{job_id}")),
        "link missing: {body}"
    );
    assert!(!body.contains("secret-job-output"), "{body}");
    assert!(!body.contains("do-not-mail-me"), "{body}");
    assert!(!messages[0].contains("secret-job-output"));
    assert!(!messages[0].contains("do-not-mail-me"));

    let succeeding = shell_template(
        &harness,
        &cookie,
        &team,
        json!({
            "name": "Successful template",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "echo fine"},
            "notify_recipients": ["ops@example.test"]
        }),
    )
    .await;
    let finished = launch_and_wait(&harness.app, &cookie, &team, &succeeding).await;
    assert_eq!(finished["status"], "successful", "{finished}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(fake.messages().len(), 1, "default events sent on success");
    assert_eq!(delivery_rows(&harness, &team).await.len(), 1);

    let succeed_mail = shell_template(
        &harness,
        &cookie,
        &team,
        json!({
            "name": "Success mail",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "echo fine"},
            "notify_recipients": ["success@example.test"],
            "notify_events": "succeeded"
        }),
    )
    .await;
    let finished = launch_and_wait(&harness.app, &cookie, &team, &succeed_mail).await;
    assert_eq!(finished["status"], "successful", "{finished}");
    let row = wait_for_delivery(&harness, &team, "job", "sent").await;
    assert_eq!(row["recipients"], json!(["success@example.test"]));
    assert_eq!(fake.messages().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn template_name_control_characters_cannot_add_mail_headers() {
    let fake = FakeSmtp::start().await;
    let harness = TestApp::boot(
        "mail-header",
        Options {
            smtp: Some(fake.smtp_config()),
            ..Options::default()
        },
    );
    let (cookie, team) = harness.sign_in().await;
    let (status, rejected) = harness
        .call(
            "POST",
            "/api/templates",
            Some(&cookie),
            Some(&team),
            Some(json!({
                "name": "Evil\r\nBcc: evil@example.test",
                "tool": "shell",
                "entrypoint": "",
                "spec": {"script": "true"}
            })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    for body in [
        json!({
            "name": "Bad recipient",
            "tool": "shell",
            "spec": {"script": "true"},
            "notify_recipients": ["ops@example.test\r\nBcc: evil@example.test"]
        }),
        json!({
            "name": "Bad event",
            "tool": "shell",
            "spec": {"script": "true"},
            "notify_recipients": ["ops@example.test"],
            "notify_events": "sometimes"
        }),
        json!({
            "name": "Bad address",
            "tool": "shell",
            "spec": {"script": "true"},
            "notify_recipients": ["not-an-address"]
        }),
    ] {
        let (status, error) = harness
            .call(
                "POST",
                "/api/templates",
                Some(&cookie),
                Some(&team),
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    }

    let template_id = shell_template(
        &harness,
        &cookie,
        &team,
        json!({
            "name": "Safe name",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "exit 1"},
            "notify_recipients": ["ops@example.test"]
        }),
    )
    .await;
    let injected = if harness.is_postgres() {
        format!(
            "UPDATE templates SET name = E'Evil\\r\\nBcc: evil@example.test' WHERE id = '{template_id}'"
        )
    } else {
        format!(
            "UPDATE templates SET name = 'Evil' || char(13) || char(10) || 'Bcc: evil@example.test' WHERE id = '{template_id}'"
        )
    };
    harness.execute_sql(&injected).await;
    let finished = launch_and_wait(&harness.app, &cookie, &team, &template_id).await;
    assert_eq!(finished["status"], "failed", "{finished}");
    wait_for_delivery(&harness, &team, "job", "sent").await;
    let messages = fake.messages();
    assert_eq!(messages.len(), 1);
    let headers = messages[0].split("\r\n\r\n").next().expect("headers");
    assert!(
        !headers
            .lines()
            .any(|line| line.to_ascii_lowercase().starts_with("bcc:")),
        "{headers}"
    );
    assert!(
        !fake
            .commands()
            .iter()
            .any(|command| command.to_ascii_lowercase().contains("evil@example.test")),
        "{:?}",
        fake.commands()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn smtp_errors_write_a_failed_delivery_row_and_retries_are_limited() {
    let fake = FakeSmtp::start_failing().await;
    let harness = TestApp::boot(
        "mail-failed-send",
        Options {
            smtp: Some(fake.smtp_config()),
            ..Options::default()
        },
    );
    let (cookie, team) = harness.sign_in().await;
    let template_id = shell_template(
        &harness,
        &cookie,
        &team,
        json!({
            "name": "Failing send",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "exit 1"},
            "notify_recipients": ["ops@example.test"]
        }),
    )
    .await;
    let finished = launch_and_wait(&harness.app, &cookie, &team, &template_id).await;
    assert_eq!(finished["status"], "failed", "{finished}");
    let row = wait_for_delivery(&harness, &team, "job", "failed").await;
    assert_eq!(row["recipients"], json!(["ops@example.test"]));
    assert!(
        !row["error"].as_str().unwrap_or("").is_empty(),
        "missing smtp error: {row}"
    );
    assert_eq!(fake.connection_count(), 3, "retry count is not bounded");
    assert!(fake.messages().is_empty());
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(fake.connection_count(), 3, "retry kept going");
    assert_eq!(
        harness
            .sql_i64("SELECT COUNT(*) FROM mail_deliveries WHERE kind = 'job'")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_smtp_password_never_appears_in_api_responses_or_logs() {
    let password_path = temp_dir("mail-password-file").join("smtp-password");
    std::fs::write(&password_path, "super-secret-smtp-pass\n").expect("password file");
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&password_path)
            .expect("metadata")
            .permissions();
        perms.set_mode(0o600);
        std::fs::set_permissions(&password_path, perms).expect("chmod");
    }
    let fake = FakeSmtp::start().await;
    let smtp = koreograf::parse_smtp_config(
        &fake.host,
        &fake.port.to_string(),
        "koreograf@example.test",
        "smtp-user",
        Some(&password_path),
        "plain",
    )
    .expect("smtp config")
    .expect("configured");
    assert!(!format!("{smtp:?}").contains("super-secret-smtp-pass"));
    let logs = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(logs.clone())
        .finish();
    let _ = tracing::subscriber::set_global_default(subscriber);
    let harness = TestApp::boot(
        "mail-secret",
        Options {
            smtp: Some(smtp),
            ..Options::default()
        },
    );
    let (cookie, team) = harness.sign_in().await;
    let (status, settings) = harness
        .call("GET", "/api/settings", Some(&cookie), None, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    let (status, status_body) = harness
        .call("GET", "/api/mail/status", Some(&cookie), Some(&team), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{status_body}");
    assert_eq!(status_body["configured"], true);
    let (status, tested) = harness
        .call(
            "POST",
            "/api/mail/test",
            Some(&cookie),
            Some(&team),
            Some(json!({"recipient": "admin@example.test"})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{tested}");
    let id = tested["id"].as_str().expect("test id");
    let mut found = None;
    for _ in 0..80 {
        let rows = delivery_rows(&harness, &team).await;
        if let Some(row) = rows.iter().find(|row| row["id"] == id) {
            found = Some(row.clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let row = found.expect("test mail delivery row");
    assert_eq!(row["kind"], "test");
    assert_eq!(row["status"], "sent", "{row}");
    let text = format!("{settings}{status_body}{tested}{row}");
    assert!(!text.contains("super-secret-smtp-pass"), "{text}");
    let log_text = logs.text();
    assert!(
        !log_text.contains("super-secret-smtp-pass"),
        "password leaked into logs: {log_text}"
    );
}

#[derive(Clone, Default)]
struct CapturedLogs(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl CapturedLogs {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("logs lock")).to_string()
    }
}

impl std::io::Write for CapturedLogs {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("logs lock").extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLogs {
    type Writer = CapturedLogs;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workflow_run_sends_mail_and_uses_workflow_retention() {
    let fake = FakeSmtp::start().await;
    let harness = TestApp::boot(
        "mail-workflow",
        Options {
            smtp: Some(fake.smtp_config()),
            ..Options::default()
        },
    );
    let (cookie, team) = harness.sign_in().await;
    let template_id = shell_template(
        &harness,
        &cookie,
        &team,
        json!({
            "name": "Workflow step",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "exit 1"}
        }),
    )
    .await;
    let (status, workflow) = harness
        .call(
            "POST",
            "/api/workflows",
            Some(&cookie),
            Some(&team),
            Some(json!({
                "name": "Mail workflow",
                "graph": {
                    "nodes": [{"id": "one", "template_id": template_id, "name": "one"}],
                    "edges": []
                },
                "notify_recipients": ["workflow@example.test"]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    assert_eq!(workflow["notify_events"], "failed");
    let workflow_id = workflow["id"].as_str().expect("workflow id");
    let (status, run) = harness
        .call(
            "POST",
            &format!("/api/workflows/{workflow_id}/launch"),
            Some(&cookie),
            Some(&team),
            Some(json!({"extra_vars": {}})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let run_id = run["id"].as_str().expect("run id");
    let finished = wait_for_workflow(&harness.app, &cookie, &team, run_id).await;
    assert_eq!(finished["status"], "failed", "{finished}");
    let row = wait_for_delivery(&harness, &team, "workflow", "sent").await;
    assert_eq!(row["template_name"], "Mail workflow");
    let body = decoded_body(&fake.messages()[0]);
    assert!(body.contains("Workflow: Mail workflow"), "{body}");
    assert!(body.contains(&format!("Run ID: {run_id}")), "{body}");
    assert!(body.contains("Result: failed"), "{body}");
    assert!(
        body.contains(&format!("/#/runs/{run_id}")),
        "workflow link missing: {body}"
    );

    let old = "2000-01-01T00:00:00Z";
    harness
        .execute_sql(&format!(
            "INSERT INTO mail_deliveries (
                id, team_id, kind, target_id, template_name, recipients, status, error, created_at
             ) VALUES ('mail-old', '{team}', 'job', '', '', '[]', 'sent', '', '{old}');"
        ))
        .await;
    harness.state.prune_hook_deliveries().expect("prune");
    assert_eq!(
        harness
            .sql_i64("SELECT COUNT(*) FROM mail_deliveries WHERE id = 'mail-old'")
            .await,
        0
    );
    assert_eq!(
        harness
            .sql_i64("SELECT COUNT(*) FROM mail_deliveries WHERE kind = 'workflow'")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_smtp_the_recipient_fields_are_flagged_and_nothing_is_sent() {
    let harness = TestApp::boot("mail-not-configured", Options::default());
    let (cookie, team) = harness.sign_in().await;
    let (status, body) = harness
        .call("GET", "/api/mail/status", Some(&cookie), Some(&team), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["configured"], false);
    let (status, error) = harness
        .call(
            "POST",
            "/api/mail/test",
            Some(&cookie),
            Some(&team),
            Some(json!({"recipient": "admin@example.test"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["error"], "smtp_is_not_configured");
    let template_id = shell_template(
        &harness,
        &cookie,
        &team,
        json!({
            "name": "No smtp",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "exit 1"},
            "notify_recipients": ["ops@example.test"]
        }),
    )
    .await;
    let finished = launch_and_wait(&harness.app, &cookie, &team, &template_id).await;
    assert_eq!(finished["status"], "failed", "{finished}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        harness
            .sql_i64("SELECT COUNT(*) FROM mail_deliveries")
            .await,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_sends_notifications_for_interrupted_jobs_and_runs() {
    let fake = FakeSmtp::start().await;
    let mut harness = TestApp::boot(
        "mail-restart",
        Options {
            smtp: Some(fake.smtp_config()),
            ..Options::default()
        },
    );
    let (cookie, team) = harness.sign_in().await;
    let template_id = shell_template(
        &harness,
        &cookie,
        &team,
        json!({
            "name": "Restart template",
            "tool": "shell",
            "entrypoint": "",
            "spec": {"script": "true"},
            "notify_recipients": ["restart-job@example.test"]
        }),
    )
    .await;
    let (status, workflow) = harness
        .call(
            "POST",
            "/api/workflows",
            Some(&cookie),
            Some(&team),
            Some(json!({
                "name": "Restart workflow",
                "graph": {
                    "nodes": [{"id": "one", "template_id": template_id, "name": "one"}],
                    "edges": []
                },
                "notify_recipients": ["restart-workflow@example.test"]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{workflow}");
    let workflow_id = workflow["id"].as_str().expect("workflow id");
    harness
        .execute_sql(&format!(
            "INSERT INTO jobs (
                id, team_id, template_id, name, tool, status, extra_vars, launched_by,
                trigger, started_at, finished_at, created_at
             ) VALUES (
                'restart-mail-job', '{team}', '{template_id}', 'Restart template', 'shell',
                'running', '{{}}', 'admin', 'manual', '2026-01-01T00:00:00Z', NULL,
                '2026-01-01T00:00:00Z'
             );
             INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at
             ) VALUES (
                'restart-mail-run', '{workflow_id}', '{team}', 'Restart workflow', 'running',
                '{{}}', 'admin', 'manual', '2026-01-01T00:00:00Z', NULL
             );"
        ))
        .await;

    harness.reboot();

    let job_row = wait_for_delivery(&harness, &team, "job", "sent").await;
    assert_eq!(job_row["target_id"], "restart-mail-job");
    assert_eq!(job_row["recipients"], json!(["restart-job@example.test"]));
    let run_row = wait_for_delivery(&harness, &team, "workflow", "sent").await;
    assert_eq!(run_row["target_id"], "restart-mail-run");
    assert_eq!(
        run_row["recipients"],
        json!(["restart-workflow@example.test"])
    );
    assert_eq!(
        harness
            .sql_i64(
                "SELECT COUNT(*) FROM jobs
                 WHERE id = 'restart-mail-job' AND status = 'failed'"
            )
            .await,
        1
    );
    assert_eq!(fake.messages().len(), 2);
}
