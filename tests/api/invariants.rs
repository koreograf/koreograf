use crate::common::*;

async fn team_id(harness: &TestApp) -> String {
    harness
        .sql_text("SELECT id FROM teams ORDER BY id LIMIT 1")
        .await
        .remove(0)
}

async fn assert_rejects(harness: &TestApp, sql: &str, label: &str) {
    assert!(
        harness.try_execute_sql(sql).await.is_err(),
        "{label} was accepted: {sql}"
    );
}

async fn assert_accepts(harness: &TestApp, sql: &str, label: &str) {
    if let Err(err) = harness.try_execute_sql(sql).await {
        panic!("{label} was rejected: {err}");
    }
}

async fn assert_status_values_are_checked(harness: &TestApp) {
    let team = team_id(harness).await;
    assert_accepts(
        harness,
        &format!(
            "INSERT INTO jobs (
                id, team_id, name, tool, status, launched_by, trigger, created_at
             ) VALUES (
                'status-open', '{team}', 'Open', 'shell', 'pending', 'admin', 'manual',
                '2026-01-01T00:00:00Z'
             )"
        ),
        "a pending job",
    )
    .await;
    assert_rejects(
        harness,
        &format!(
            "INSERT INTO jobs (
                id, team_id, name, tool, status, launched_by, trigger, created_at
             ) VALUES (
                'status-bogus', '{team}', 'Bogus', 'shell', 'bogus', 'admin', 'manual',
                '2026-01-01T00:00:00Z'
             )"
        ),
        "a job with an unknown status",
    )
    .await;
    assert_rejects(
        harness,
        "UPDATE jobs SET status = 'bogus' WHERE id = 'status-open'",
        "a job status update to an unknown value",
    )
    .await;

    assert_accepts(
        harness,
        &format!(
            "INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at
             ) VALUES (
                'run-open', NULL, '{team}', 'Open', 'running', '{{}}', 'admin', 'manual',
                '2026-01-01T00:00:00Z', NULL
             )"
        ),
        "a running workflow run",
    )
    .await;
    assert_rejects(
        harness,
        &format!(
            "INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at
             ) VALUES (
                'run-bogus', NULL, '{team}', 'Bogus', 'bogus', '{{}}', 'admin', 'manual',
                '2026-01-01T00:00:00Z', NULL
             )"
        ),
        "a workflow run with an unknown status",
    )
    .await;
    assert_rejects(
        harness,
        "UPDATE workflow_jobs SET status = 'bogus' WHERE id = 'run-open'",
        "a workflow run status update to an unknown value",
    )
    .await;

    assert_accepts(
        harness,
        "INSERT INTO workflow_nodes (workflow_job_id, node_id, phase, job_id)
         VALUES ('run-open', 'node-open', 'pending', NULL)",
        "a pending workflow node",
    )
    .await;
    assert_rejects(
        harness,
        "INSERT INTO workflow_nodes (workflow_job_id, node_id, phase, job_id)
         VALUES ('run-open', 'node-bogus', 'bogus', NULL)",
        "a workflow node with an unknown phase",
    )
    .await;
    assert_rejects(
        harness,
        "UPDATE workflow_nodes SET phase = 'bogus' WHERE workflow_job_id = 'run-open'
         AND node_id = 'node-open'",
        "a workflow node phase update to an unknown value",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn status_values_are_checked_by_the_database() {
    let sqlite = TestApp::boot_sqlite("invariants-status-sqlite", Options::default());
    assert_status_values_are_checked(&sqlite).await;
    drop(sqlite);
    if let Some(postgres) = TestApp::boot_postgres("invariants-status-pg", Options::default()).await
    {
        assert_status_values_are_checked(&postgres).await;
    }
}

async fn assert_finished_at_matches_the_status(harness: &TestApp) {
    let team = team_id(harness).await;
    assert_rejects(
        harness,
        &format!(
            "INSERT INTO jobs (
                id, team_id, name, tool, status, launched_by, trigger, created_at
             ) VALUES (
                'finished-missing', '{team}', 'Missing', 'shell', 'successful', 'admin',
                'manual', '2026-01-01T00:00:00Z'
             )"
        ),
        "a terminal job without finished_at",
    )
    .await;
    assert_rejects(
        harness,
        &format!(
            "INSERT INTO jobs (
                id, team_id, name, tool, status, launched_by, trigger, created_at, finished_at
             ) VALUES (
                'finished-early', '{team}', 'Early', 'shell', 'pending', 'admin', 'manual',
                '2026-01-01T00:00:00Z', '2026-01-01T00:01:00Z'
             )"
        ),
        "a pending job with finished_at",
    )
    .await;
    assert_accepts(
        harness,
        &format!(
            "INSERT INTO jobs (
                id, team_id, name, tool, status, launched_by, trigger, created_at
             ) VALUES (
                'finished-open', '{team}', 'Open', 'shell', 'running', 'admin', 'manual',
                '2026-01-01T00:00:00Z'
             )"
        ),
        "a running job",
    )
    .await;
    assert_rejects(
        harness,
        "UPDATE jobs SET status = 'successful' WHERE id = 'finished-open'",
        "finishing a job without finished_at",
    )
    .await;
    assert_accepts(
        harness,
        "UPDATE jobs SET status = 'successful', finished_at = '2026-01-01T00:02:00Z'
         WHERE id = 'finished-open'",
        "finishing a job with finished_at",
    )
    .await;

    assert_rejects(
        harness,
        &format!(
            "INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at
             ) VALUES (
                'run-finished-missing', NULL, '{team}', 'Missing', 'failed', '{{}}', 'admin',
                'manual', '2026-01-01T00:00:00Z', NULL
             )"
        ),
        "a terminal workflow run without finished_at",
    )
    .await;
    assert_rejects(
        harness,
        &format!(
            "INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at
             ) VALUES (
                'run-finished-early', NULL, '{team}', 'Early', 'pending', '{{}}', 'admin',
                'manual', '2026-01-01T00:00:00Z', '2026-01-01T00:01:00Z'
             )"
        ),
        "a pending workflow run with finished_at",
    )
    .await;
    assert_accepts(
        harness,
        &format!(
            "INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at
             ) VALUES (
                'run-finished-open', NULL, '{team}', 'Open', 'running', '{{}}', 'admin',
                'manual', '2026-01-01T00:00:00Z', NULL
             )"
        ),
        "a running workflow run",
    )
    .await;
    assert_rejects(
        harness,
        "UPDATE workflow_jobs SET status = 'failed' WHERE id = 'run-finished-open'",
        "finishing a workflow run without finished_at",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn finished_at_must_match_the_terminal_status() {
    let sqlite = TestApp::boot_sqlite("invariants-finished-sqlite", Options::default());
    assert_finished_at_matches_the_status(&sqlite).await;
    drop(sqlite);
    if let Some(postgres) =
        TestApp::boot_postgres("invariants-finished-pg", Options::default()).await
    {
        assert_finished_at_matches_the_status(&postgres).await;
    }
}

async fn assert_terminal_statuses_are_sticky(harness: &TestApp) {
    let team = team_id(harness).await;
    for (id, status, next) in [
        ("sticky-job-canceled", "canceled", "failed"),
        ("sticky-job-successful", "successful", "failed"),
        ("sticky-job-failed", "failed", "successful"),
    ] {
        assert_accepts(
            harness,
            &format!(
                "INSERT INTO jobs (
                    id, team_id, name, tool, status, launched_by, trigger, created_at,
                    finished_at
                 ) VALUES (
                    '{id}', '{team}', '{id}', 'shell', '{status}', 'admin', 'manual',
                    '2026-01-01T00:00:00Z', '2026-01-01T00:01:00Z'
                 )"
            ),
            "a terminal job",
        )
        .await;
        assert_rejects(
            harness,
            &format!("UPDATE jobs SET status = '{next}' WHERE id = '{id}'"),
            "a terminal job status change",
        )
        .await;
    }
    assert_accepts(
        harness,
        "UPDATE jobs SET finished_at = '2026-01-01T00:02:00Z'
         WHERE id = 'sticky-job-canceled'",
        "a finished_at rewrite that keeps the status",
    )
    .await;

    for (id, status, next) in [
        ("sticky-run-canceled", "canceled", "successful"),
        ("sticky-run-successful", "successful", "failed"),
        ("sticky-run-failed", "failed", "successful"),
    ] {
        assert_accepts(
            harness,
            &format!(
                "INSERT INTO workflow_jobs (
                    id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                    created_at, finished_at
                 ) VALUES (
                    '{id}', NULL, '{team}', '{id}', '{status}', '{{}}', 'admin', 'manual',
                    '2026-01-01T00:00:00Z', '2026-01-01T00:01:00Z'
                 )"
            ),
            "a terminal workflow run",
        )
        .await;
        assert_rejects(
            harness,
            &format!("UPDATE workflow_jobs SET status = '{next}' WHERE id = '{id}'"),
            "a terminal workflow run status change",
        )
        .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn terminal_statuses_are_sticky_in_the_database() {
    let sqlite = TestApp::boot_sqlite("invariants-sticky-sqlite", Options::default());
    assert_terminal_statuses_are_sticky(&sqlite).await;
    drop(sqlite);
    if let Some(postgres) = TestApp::boot_postgres("invariants-sticky-pg", Options::default()).await
    {
        assert_terminal_statuses_are_sticky(&postgres).await;
    }
}

async fn assert_group_positions_are_unique(harness: &TestApp) {
    harness
        .execute_sql(
            "INSERT INTO teams (id, name, description, created_at)
             VALUES ('invariants-team', 'Invariants team', '', '2026-01-01T00:00:00Z')",
        )
        .await;
    harness
        .execute_sql(
            "INSERT INTO template_groups (id, team_id, name, position)
             VALUES ('group-a', 'invariants-team', 'A', 0),
                    ('group-b', 'invariants-team', 'B', 1)",
        )
        .await;
    assert_rejects(
        harness,
        "INSERT INTO template_groups (id, team_id, name, position)
         VALUES ('group-c', 'invariants-team', 'C', 1)",
        "a duplicate group position",
    )
    .await;
    assert_rejects(
        harness,
        "UPDATE template_groups SET position = 0 WHERE id = 'group-b'",
        "a group position update onto another group",
    )
    .await;
    assert_accepts(
        harness,
        "UPDATE template_groups SET position = 2 WHERE id = 'group-b'",
        "a group position update into a free slot",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn template_group_positions_are_unique_in_the_database() {
    let sqlite = TestApp::boot_sqlite("invariants-groups-sqlite", Options::default());
    assert_group_positions_are_unique(&sqlite).await;
    drop(sqlite);
    if let Some(postgres) = TestApp::boot_postgres("invariants-groups-pg", Options::default()).await
    {
        assert_group_positions_are_unique(&postgres).await;
    }
}

async fn assert_the_last_admin_is_kept(harness: &TestApp) {
    assert_rejects(
        harness,
        "UPDATE users SET is_admin = 0 WHERE username = 'admin'",
        "demoting the last active administrator",
    )
    .await;
    assert_rejects(
        harness,
        "UPDATE users SET disabled = 1 WHERE username = 'admin'",
        "disabling the last active administrator",
    )
    .await;
    assert_rejects(
        harness,
        "DELETE FROM users WHERE username = 'admin'",
        "deleting the last active administrator",
    )
    .await;
    let status = harness
        .sql_text("SELECT is_admin || '|' || disabled FROM users WHERE username = 'admin'")
        .await;
    assert_eq!(status, vec!["1|0".to_string()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_active_admin_cannot_be_removed_by_the_database() {
    let sqlite = TestApp::boot_sqlite("invariants-admin-sqlite", Options::default());
    assert_the_last_admin_is_kept(&sqlite).await;
    drop(sqlite);
    if let Some(postgres) = TestApp::boot_postgres("invariants-admin-pg", Options::default()).await
    {
        assert_the_last_admin_is_kept(&postgres).await;
    }
}

#[cfg(feature = "test-helpers")]
async fn assert_cancel_survives_settle(harness: &TestApp) {
    let team = team_id(harness).await;
    harness
        .execute_sql(&format!(
            "INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at
             ) VALUES (
                'cancel-settle', NULL, '{team}', 'Cancel then settle', 'running', '{{}}',
                'admin', 'manual', '2026-01-01T00:00:00Z', NULL
             )"
        ))
        .await;
    koreograf::cancel_workflow_for_test(&harness.state, "cancel-settle").expect("cancel");
    koreograf::settle_workflow_for_test(&harness.state, "cancel-settle", "successful")
        .expect("settle");
    let status = harness
        .sql_text("SELECT status FROM workflow_jobs WHERE id = 'cancel-settle'")
        .await;
    assert_eq!(status, vec!["canceled".to_string()]);
    let finished = harness
        .sql_text("SELECT COALESCE(finished_at, '') FROM workflow_jobs WHERE id = 'cancel-settle'")
        .await;
    assert!(!finished[0].is_empty(), "the cancel stored no finish time");
}

#[cfg(feature = "test-helpers")]
#[tokio::test(flavor = "multi_thread")]
async fn canceling_a_run_keeps_it_canceled_after_the_settle_path() {
    let sqlite = TestApp::boot_sqlite("invariants-settle-sqlite", Options::default());
    assert_cancel_survives_settle(&sqlite).await;
    drop(sqlite);
    if let Some(postgres) = TestApp::boot_postgres("invariants-settle-pg", Options::default()).await
    {
        assert_cancel_survives_settle(&postgres).await;
    }
}
