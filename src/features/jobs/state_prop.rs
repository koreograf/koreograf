#![allow(
    clippy::indexing_slicing,
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "test modules use fixed fixture indices and long arrange blocks"
)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::test_runner::{Config as ProptestConfig, TestRunner};

use crate::backend::{Backend, PostgresBackend, SqliteBackend};
use crate::config::DatabaseConfig;
use crate::db::{Job, WorkflowJob};
use crate::features::workflows::NodePhase;

const MAX_STEPS: usize = 30;
const CASES: u32 = 64;
const PARITY_CASES: u32 = 64;
const RESTART_LINE: &str = "The server restarted before this job finished.";

struct Postgres {
    runtime: tokio::runtime::Runtime,
    backend: PostgresBackend,
}

static POSTGRES: LazyLock<Option<Postgres>> = LazyLock::new(|| {
    let url = std::env::var("KOREOGRAF_TEST_POSTGRES_URL").ok()?;
    if url.trim().is_empty() {
        return None;
    }
    let DatabaseConfig::Postgres(config) =
        crate::config::parse_database_config(&url, None, None).ok()?
    else {
        return None;
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("postgres runtime");
    let backend = runtime
        .block_on(async { PostgresBackend::open(&config) })
        .expect("open postgres backend");
    Some(Postgres { runtime, backend })
});

static POSTGRES_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

fn postgres() -> Option<&'static Postgres> {
    let database = POSTGRES.as_ref();
    if database.is_none() {
        eprintln!("skipping PostgreSQL checks: KOREOGRAF_TEST_POSTGRES_URL is not set or empty");
    }
    database
}

fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        max_shrink_iters: 128,
        source_file: Some(file!()),
        ..ProptestConfig::default()
    }
}

fn unique(label: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!(
        "{label}-{}-{}-",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn pick_mut<T>(items: &mut [T], slot: u8) -> Option<&mut T> {
    if items.is_empty() {
        None
    } else {
        items.get_mut(usize::from(slot) % items.len())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JobStatus {
    Pending,
    Running,
    Successful,
    Failed,
    Canceled,
}

impl JobStatus {
    fn as_db(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Successful => "successful",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
        }
    }

    fn terminal(self) -> bool {
        matches!(self, Self::Successful | Self::Failed | Self::Canceled)
    }
}

#[derive(Clone, Copy, Debug)]
enum JobOp {
    Launch,
    Start(u8),
    Finish(u8, bool),
    Cancel(u8),
    Reconcile,
}

fn job_op() -> impl Strategy<Value = JobOp> {
    prop_oneof![
        4 => Just(JobOp::Launch),
        4 => any::<u8>().prop_map(JobOp::Start),
        3 => (any::<u8>(), any::<bool>()).prop_map(|(slot, failed)| JobOp::Finish(slot, failed)),
        2 => any::<u8>().prop_map(JobOp::Cancel),
        1 => Just(JobOp::Reconcile),
    ]
}

struct JobModel {
    id: String,
    status: JobStatus,
    started: bool,
    finished: bool,
    events: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct JobView {
    status: String,
    started: bool,
    finished: bool,
    events: usize,
}

fn expected_jobs(model: &[JobModel]) -> Vec<JobView> {
    model
        .iter()
        .map(|job| JobView {
            status: job.status.as_db().to_string(),
            started: job.started,
            finished: job.finished,
            events: job.events,
        })
        .collect()
}

fn job_snapshot(backend: &dyn Backend, model: &[JobModel]) -> Result<Vec<JobView>, TestCaseError> {
    model
        .iter()
        .map(|job| {
            let row = backend
                .job(&job.id)?
                .ok_or_else(|| TestCaseError::fail(format!("job {} is missing", job.id)))?;
            let events = backend.events_after(&job.id, 0, 1_000)?.len();
            Ok(JobView {
                status: row.status,
                started: row.started_at.is_some(),
                finished: row.finished_at.is_some(),
                events,
            })
        })
        .collect()
}

fn check_jobs(
    backend: &dyn Backend,
    model: &[JobModel],
    step: usize,
) -> Result<Vec<JobView>, TestCaseError> {
    let actual = job_snapshot(backend, model)?;
    prop_assert_eq!(&actual, &expected_jobs(model), "step {}", step);
    Ok(actual)
}

fn apply_job_op(
    backend: &dyn Backend,
    model: &mut Vec<JobModel>,
    op: JobOp,
    prefix: &str,
    step: usize,
) -> Result<(), TestCaseError> {
    match op {
        JobOp::Launch => {
            let id = format!("{prefix}job-{:03}", model.len());
            backend.insert_job(&Job {
                id: id.clone(),
                team_id: "team".into(),
                template_id: None,
                workflow_job_id: None,
                workflow_node_id: None,
                name: "Model job".into(),
                tool: "shell".into(),
                status: "pending".into(),
                extra_vars: "{}".into(),
                launched_by: "admin".into(),
                trigger: "manual".into(),
                started_at: None,
                finished_at: None,
                created_at: crate::db::now(),
                parameters: "{}".into(),
                failed_hosts: "[]".into(),
            })?;
            model.push(JobModel {
                id,
                status: JobStatus::Pending,
                started: false,
                finished: false,
                events: 0,
            });
        }
        JobOp::Start(slot) => {
            if let Some(job) = pick_mut(model, slot) {
                let changed = backend.mark_running(&job.id)?;
                if job.status == JobStatus::Pending {
                    prop_assert!(changed, "start at step {}", step);
                    job.status = JobStatus::Running;
                    job.started = true;
                } else {
                    prop_assert!(!changed, "start at step {}", step);
                }
            }
        }
        JobOp::Finish(slot, failed) => {
            let outcome = if failed {
                JobStatus::Failed
            } else {
                JobStatus::Successful
            };
            if let Some(job) = pick_mut(model, slot) {
                let changed = backend.finish_job(&job.id, outcome.as_db())?;
                if job.status.terminal() {
                    prop_assert!(!changed, "finish at step {}", step);
                } else {
                    prop_assert!(changed, "finish at step {}", step);
                    job.status = outcome;
                    job.finished = true;
                }
            }
        }
        JobOp::Cancel(slot) => {
            if let Some(job) = pick_mut(model, slot) {
                let changed = backend.finish_job(&job.id, "canceled")?;
                if job.status.terminal() {
                    prop_assert!(!changed, "cancel at step {}", step);
                } else {
                    prop_assert!(changed, "cancel at step {}", step);
                    backend.insert_event(&job.id, "system", "Cancel requested.")?;
                    job.status = JobStatus::Canceled;
                    job.finished = true;
                    job.events += 1;
                }
            }
        }
        JobOp::Reconcile => {
            let interrupted = backend.reconcile_interrupted(RESTART_LINE)?;
            let expected: Vec<String> = model
                .iter()
                .filter(|job| !job.status.terminal())
                .map(|job| job.id.clone())
                .collect();
            let actual: Vec<String> = interrupted
                .job_ids
                .iter()
                .filter(|id| id.starts_with(prefix))
                .cloned()
                .collect();
            prop_assert_eq!(&actual, &expected, "reconcile at step {}", step);
            for job in model.iter_mut().filter(|job| !job.status.terminal()) {
                job.status = JobStatus::Failed;
                job.finished = true;
                job.events += 1;
            }
            let again = backend.reconcile_interrupted(RESTART_LINE)?;
            prop_assert!(
                !again.job_ids.iter().any(|id| id.starts_with(prefix)),
                "second reconcile at step {}",
                step
            );
        }
    }
    check_jobs(backend, model, step)?;
    Ok(())
}

fn run_job_ops(
    backend: &dyn Backend,
    ops: &[JobOp],
    prefix: &str,
) -> Result<Vec<Vec<JobView>>, TestCaseError> {
    let mut model = Vec::new();
    let mut snapshots = Vec::with_capacity(ops.len());
    for (step, op) in ops.iter().copied().enumerate() {
        apply_job_op(backend, &mut model, op, prefix, step)?;
        snapshots.push(job_snapshot(backend, &model)?);
    }
    Ok(snapshots)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunStatus {
    Running,
    Successful,
    Failed,
    Canceled,
}

impl RunStatus {
    fn as_db(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Successful => "successful",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
        }
    }

    fn terminal(self) -> bool {
        matches!(self, Self::Successful | Self::Failed | Self::Canceled)
    }
}

#[derive(Clone, Copy, Debug)]
enum RunOp {
    Launch(u8),
    StartNode(u8, u8),
    FinishNode(u8, u8, bool),
    Settle(u8, bool),
    Cancel(u8),
    Reconcile,
}

fn run_op() -> impl Strategy<Value = RunOp> {
    prop_oneof![
        3 => any::<u8>().prop_map(RunOp::Launch),
        4 => (any::<u8>(), any::<u8>()).prop_map(|(run, node)| RunOp::StartNode(run, node)),
        4 => (any::<u8>(), any::<u8>(), any::<bool>())
            .prop_map(|(run, node, failed)| RunOp::FinishNode(run, node, failed)),
        2 => (any::<u8>(), any::<bool>()).prop_map(|(run, failed)| RunOp::Settle(run, failed)),
        2 => any::<u8>().prop_map(RunOp::Cancel),
        1 => Just(RunOp::Reconcile),
    ]
}

struct RunModel {
    id: String,
    status: RunStatus,
    finished: bool,
    nodes: Vec<(String, NodePhase)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RunView {
    status: String,
    finished: bool,
    nodes: Vec<(String, String)>,
}

fn expected_runs(model: &[RunModel]) -> Vec<RunView> {
    model
        .iter()
        .map(|run| RunView {
            status: run.status.as_db().to_string(),
            finished: run.finished,
            nodes: run
                .nodes
                .iter()
                .map(|(id, phase)| (id.clone(), phase.as_db().to_string()))
                .collect(),
        })
        .collect()
}

fn run_snapshot(backend: &dyn Backend, model: &[RunModel]) -> Result<Vec<RunView>, TestCaseError> {
    model
        .iter()
        .map(|run| {
            let row = backend.workflow_job(&run.id)?.ok_or_else(|| {
                TestCaseError::fail(format!("workflow run {} is missing", run.id))
            })?;
            let mut nodes = backend.workflow_nodes(&run.id)?;
            nodes.sort_by(|left, right| left.node_id.cmp(&right.node_id));
            Ok(RunView {
                status: row.status,
                finished: row.finished_at.is_some(),
                nodes: nodes
                    .into_iter()
                    .map(|node| (node.node_id, node.phase))
                    .collect(),
            })
        })
        .collect()
}

fn check_runs(
    backend: &dyn Backend,
    model: &[RunModel],
    step: usize,
) -> Result<Vec<RunView>, TestCaseError> {
    let actual = run_snapshot(backend, model)?;
    prop_assert_eq!(&actual, &expected_runs(model), "step {}", step);
    Ok(actual)
}

fn apply_run_op(
    backend: &dyn Backend,
    model: &mut Vec<RunModel>,
    op: RunOp,
    prefix: &str,
    step: usize,
) -> Result<(), TestCaseError> {
    match op {
        RunOp::Launch(nodes) => {
            let id = format!("{prefix}run-{:03}", model.len());
            backend.insert_workflow_job(&WorkflowJob {
                id: id.clone(),
                workflow_id: None,
                team_id: "team".into(),
                name: "Model run".into(),
                status: "running".into(),
                extra_vars: "{}".into(),
                launched_by: "admin".into(),
                trigger: "manual".into(),
                created_at: crate::db::now(),
                finished_at: None,
                graph: "{}".into(),
            })?;
            let count = 1 + usize::from(nodes % 3);
            let mut rows = Vec::with_capacity(count);
            for index in 0..count {
                let node = format!("n{index}");
                backend.insert_workflow_node(&id, &node)?;
                rows.push((node, NodePhase::Pending));
            }
            model.push(RunModel {
                id,
                status: RunStatus::Running,
                finished: false,
                nodes: rows,
            });
        }
        RunOp::StartNode(run_slot, node_slot) => {
            if let Some(run) = pick_mut(model, run_slot) {
                if !run.status.terminal() {
                    let run_id = run.id.clone();
                    if let Some((node_id, phase)) = pick_mut(&mut run.nodes, node_slot) {
                        if *phase == NodePhase::Pending {
                            backend.set_workflow_node(&run_id, node_id, "running", None)?;
                            *phase = NodePhase::Running;
                        }
                    }
                }
            }
        }
        RunOp::FinishNode(run_slot, node_slot, failed) => {
            if let Some(run) = pick_mut(model, run_slot) {
                if !run.status.terminal() {
                    let run_id = run.id.clone();
                    if let Some((node_id, phase)) = pick_mut(&mut run.nodes, node_slot) {
                        if *phase == NodePhase::Pending || *phase == NodePhase::Running {
                            let target = if failed {
                                NodePhase::Failed
                            } else {
                                NodePhase::Success
                            };
                            backend.set_workflow_node(&run_id, node_id, target.as_db(), None)?;
                            *phase = target;
                        }
                    }
                }
            }
        }
        RunOp::Settle(run_slot, failed) => {
            let outcome = if failed {
                RunStatus::Failed
            } else {
                RunStatus::Successful
            };
            if let Some(run) = pick_mut(model, run_slot) {
                if run.status.terminal() {
                    let changed = backend.set_workflow_status(&run.id, outcome.as_db(), true)?;
                    prop_assert!(!changed, "settle at step {}", step);
                } else if run.nodes.iter().all(|(_, phase)| phase.is_terminal()) {
                    let changed = backend.set_workflow_status(&run.id, outcome.as_db(), true)?;
                    prop_assert!(changed, "settle at step {}", step);
                    run.status = outcome;
                    run.finished = true;
                }
            }
        }
        RunOp::Cancel(run_slot) => {
            if let Some(run) = pick_mut(model, run_slot) {
                if run.status.terminal() {
                    let changed = backend.set_workflow_status(&run.id, "canceled", true)?;
                    prop_assert!(!changed, "cancel at step {}", step);
                } else {
                    let changed = backend.set_workflow_status(&run.id, "canceled", true)?;
                    prop_assert!(changed, "cancel at step {}", step);
                    run.status = RunStatus::Canceled;
                    run.finished = true;
                    for (node_id, phase) in run.nodes.iter_mut() {
                        if !phase.is_terminal() {
                            backend.set_workflow_node(
                                &run.id,
                                node_id,
                                NodePhase::Failed.as_db(),
                                None,
                            )?;
                            *phase = NodePhase::Failed;
                        }
                    }
                }
            }
        }
        RunOp::Reconcile => {
            let expected = model.iter().filter(|run| !run.status.terminal()).count();
            let interrupted = backend.reconcile_interrupted(RESTART_LINE)?;
            if backend.engine() == "sqlite" {
                prop_assert_eq!(
                    interrupted.workflow_jobs,
                    i64::try_from(expected).expect("run count fits"),
                    "reconcile at step {}",
                    step
                );
            } else {
                prop_assert!(
                    interrupted.workflow_jobs >= i64::try_from(expected).expect("run count fits"),
                    "reconcile at step {}",
                    step
                );
            }
            for run in model.iter_mut().filter(|run| !run.status.terminal()) {
                run.status = RunStatus::Failed;
                run.finished = true;
                for (_, phase) in run.nodes.iter_mut() {
                    *phase = match *phase {
                        NodePhase::Running => NodePhase::Failed,
                        NodePhase::Pending => NodePhase::Skipped,
                        terminal => terminal,
                    };
                }
            }
            let first = run_snapshot(backend, model)?;
            backend.reconcile_interrupted(RESTART_LINE)?;
            let second = run_snapshot(backend, model)?;
            prop_assert_eq!(&second, &first, "second reconcile at step {}", step);
        }
    }
    check_runs(backend, model, step)?;
    Ok(())
}

fn run_run_ops(
    backend: &dyn Backend,
    ops: &[RunOp],
    prefix: &str,
) -> Result<Vec<Vec<RunView>>, TestCaseError> {
    let mut model = Vec::new();
    let mut snapshots = Vec::with_capacity(ops.len());
    for (step, op) in ops.iter().copied().enumerate() {
        apply_run_op(backend, &mut model, op, prefix, step)?;
        snapshots.push(run_snapshot(backend, &model)?);
    }
    Ok(snapshots)
}

#[test]
fn job_lifecycle_matches_the_model() {
    let postgres = postgres();
    let strategy = vec(job_op(), 1..=MAX_STEPS);
    let mut runner = TestRunner::new(config(CASES));
    runner
        .run(&strategy, |ops| {
            let sqlite = SqliteBackend::in_memory().expect("sqlite backend");
            run_job_ops(&sqlite, &ops, &unique("job-sqlite"))?;
            if let Some(database) = postgres {
                let _guard = POSTGRES_LOCK
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                database.runtime.block_on(async {
                    run_job_ops(&database.backend, &ops, &unique("job-postgres"))
                })?;
            }
            Ok(())
        })
        .expect("job lifecycle property");
}

#[test]
fn workflow_run_lifecycle_matches_the_model() {
    let postgres = postgres();
    let strategy = vec(run_op(), 1..=MAX_STEPS);
    let mut runner = TestRunner::new(config(CASES));
    runner
        .run(&strategy, |ops| {
            let sqlite = SqliteBackend::in_memory().expect("sqlite backend");
            run_run_ops(&sqlite, &ops, &unique("run-sqlite"))?;
            if let Some(database) = postgres {
                let _guard = POSTGRES_LOCK
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                database.runtime.block_on(async {
                    run_run_ops(&database.backend, &ops, &unique("run-postgres"))
                })?;
            }
            Ok(())
        })
        .expect("workflow run lifecycle property");
}

#[test]
fn both_backends_agree_on_lifecycle_transitions() {
    let Some(database) = postgres() else {
        return;
    };
    let strategy = (
        vec(job_op(), 1..=MAX_STEPS / 2),
        vec(run_op(), 1..=MAX_STEPS / 2),
    );
    let mut runner = TestRunner::new(config(PARITY_CASES));
    runner
        .run(&strategy, |(job_ops, run_ops)| {
            let sqlite = SqliteBackend::in_memory().expect("sqlite backend");
            let sqlite_prefix = unique("parity-sqlite");
            let sqlite_jobs = run_job_ops(&sqlite, &job_ops, &sqlite_prefix)?;
            let sqlite_runs = run_run_ops(&sqlite, &run_ops, &sqlite_prefix)?;

            let _guard = POSTGRES_LOCK
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let postgres_prefix = unique("parity-postgres");
            let (postgres_jobs, postgres_runs) = database.runtime.block_on(async {
                let jobs = run_job_ops(&database.backend, &job_ops, &postgres_prefix)?;
                let runs = run_run_ops(&database.backend, &run_ops, &postgres_prefix)?;
                Ok::<_, TestCaseError>((jobs, runs))
            })?;

            prop_assert_eq!(sqlite_jobs.len(), postgres_jobs.len(), "job step count");
            for (step, (sqlite, postgres)) in sqlite_jobs.iter().zip(&postgres_jobs).enumerate() {
                prop_assert_eq!(sqlite, postgres, "job step {}", step);
            }
            prop_assert_eq!(sqlite_runs.len(), postgres_runs.len(), "run step count");
            for (step, (sqlite, postgres)) in sqlite_runs.iter().zip(&postgres_runs).enumerate() {
                prop_assert_eq!(sqlite, postgres, "run step {}", step);
            }
            Ok(())
        })
        .expect("backend parity property");
}
