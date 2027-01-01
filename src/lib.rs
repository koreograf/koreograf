//! Koreograf runs team-scoped automation jobs.
//!
//! The binary is the whole prototype: a small HTTP API, a browser UI, and a
//! job runner that keeps Ansible collections, roles and OpenTofu plugins in a
//! persistent cache. This is not a feature-complete AWX replacement.

#![forbid(unsafe_code)]

mod ansible_events;
mod backend;
#[cfg(feature = "test-helpers")]
#[doc(hidden)]
pub mod bench;
mod cacheinfo;
mod config;
mod crypto;
mod datalock;
mod db;
mod entrypoint;
mod error;
mod features;
mod health;
mod hex;
mod hooks;
mod http;
mod i18n;
pub mod llm {
    pub use crate::features::assistant::{
        complete, config_for, from_env, parse, ChatBody, ChatMessage, LlmConfig, LlmConfigError,
        LlmError, LlmSetup, PendingActionResponse,
    };
}
pub mod mcp {
    pub use crate::features::assistant::{requested, run, Client, Error, JobQuery, Server};
}
mod portable;
mod preflight;
mod redact;
mod runner;
#[cfg(test)]
mod schema_prop;
mod seed;
mod store;
mod timezone;
mod tls;
mod tofu_events;

use std::collections::{HashMap, HashSet};
#[cfg(any(test, feature = "test-helpers"))]
use std::sync::Condvar;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;

use crate::backend::Backend;
use crate::error::ApiError;
use crate::features::jobs::store::Interrupted;
use crate::runner::RunningProc;

pub use config::{
    database_from_env, parse_database_config, parse_smtp_config, Config, CookieSecure,
    DatabaseConfig, LdapConfig, LocalJobs, PostgresConfig, RunnerMode, SmtpConfig, SmtpTls,
    SslMode,
};
pub use datalock::lock_data_directory;
pub use entrypoint::{entrypoint, entrypoint_requested};
pub use features::credentials::{askpass, askpass_kind, git_ssh, git_ssh_requested, AskpassKind};
pub use features::operations::{db_migrate, db_migrate_requested, DATABASE_CHECK_IDS};
pub use health::{healthcheck, healthcheck_requested};

#[cfg(feature = "test-helpers")]
pub fn cancel_workflow_for_test(state: &Shared, id: &str) -> Result<(), ApiError> {
    crate::features::jobs::cancel_workflow(state, id)
}

#[cfg(feature = "test-helpers")]
pub fn settle_workflow_for_test(state: &Shared, id: &str, status: &str) -> Result<(), ApiError> {
    crate::features::jobs::settle(state, id, status)
}

#[cfg(feature = "test-helpers")]
pub fn cache_walks_for_test(team: &str) -> usize {
    cacheinfo::walk_count(team)
}

#[cfg(feature = "test-helpers")]
pub fn reset_cache_walks_for_test(team: &str) {
    cacheinfo::reset_walks(team);
}

#[cfg(feature = "test-helpers")]
pub fn inventory_parse_count() -> usize {
    features::inventories::parse_calls()
}

#[cfg(feature = "test-helpers")]
pub fn reset_inventory_parse_count() {
    features::inventories::reset_parse_calls();
}

#[cfg(feature = "test-helpers")]
pub fn constructed_evaluation_count() -> usize {
    features::inventories::evaluation_calls()
}

#[cfg(feature = "test-helpers")]
pub fn reset_constructed_evaluation_count() {
    features::inventories::reset_evaluation_calls();
}

#[cfg(feature = "test-helpers")]
pub fn clear_inventory_cache(state: &Shared) {
    state.inventory_cache.clear_static();
}

#[cfg(feature = "test-helpers")]
pub fn arm_restore_pause_for_test(state: &Shared) {
    state.restore_pause.arm();
}

#[cfg(feature = "test-helpers")]
pub fn wait_restore_paused_for_test(state: &Shared) -> bool {
    state
        .restore_pause
        .wait_until_paused(Duration::from_secs(10))
}

#[cfg(feature = "test-helpers")]
pub fn release_restore_pause_for_test(state: &Shared) {
    state.restore_pause.release();
}

#[cfg(feature = "test-helpers")]
pub fn arm_restore_enter_pause_for_test(state: &Shared) {
    state.restore_enter_pause.arm();
}

#[cfg(feature = "test-helpers")]
pub fn wait_restore_enter_paused_for_test(state: &Shared) -> bool {
    state
        .restore_enter_pause
        .wait_until_paused(Duration::from_secs(10))
}

#[cfg(feature = "test-helpers")]
pub fn release_restore_enter_pause_for_test(state: &Shared) {
    state.restore_enter_pause.release();
}

#[cfg(feature = "test-helpers")]
pub fn queue_pending_job_for_test(state: &Shared, team_id: &str) -> Result<String, ApiError> {
    features::jobs::queue_pending_job_for_test(state, team_id)
}

#[cfg(feature = "test-helpers")]
pub fn job_status_for_test(state: &Shared, job_id: &str) -> Result<Option<String>, ApiError> {
    Ok(state.store().job(job_id)?.map(|job| job.status))
}

#[cfg(feature = "test-helpers")]
pub fn set_maintenance_for_test(state: &Shared, active: bool) {
    if let Ok(mut runtime) = state.migration.lock() {
        runtime.maintenance_since = active.then(crate::db::now);
        if !active {
            runtime.maintenance_reason = None;
        }
    }
}

/// Pauses the next schedule start so a test can set maintenance mode after a
/// pass has begun and before that schedule starts.
#[cfg(feature = "test-helpers")]
pub struct ScheduleStartGate {
    entered: std::sync::mpsc::Sender<()>,
    resume: std::sync::mpsc::Receiver<()>,
}

#[cfg(feature = "test-helpers")]
pub fn arm_schedule_start_gate_for_test(
    state: &Shared,
) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel();
    if let Ok(mut slot) = state.schedule_start_gate.lock() {
        *slot = Some(ScheduleStartGate {
            entered: entered_tx,
            resume: resume_rx,
        });
    }
    (entered_rx, resume_tx)
}

#[cfg(feature = "test-helpers")]
pub(crate) fn wait_schedule_start_gate(state: &Shared) {
    let gate = state
        .schedule_start_gate
        .lock()
        .ok()
        .and_then(|mut slot| slot.take());
    if let Some(gate) = gate {
        let _ = gate.entered.send(());
        let _ = gate.resume.recv();
    }
}

/// Makes the next restore fail while installing the backup key.
#[cfg(feature = "test-helpers")]
pub fn fail_next_restore_install_key(data_dir: &std::path::Path) {
    features::operations::fail_next_restore_install_key(data_dir);
}

/// Makes the next restore fail while replacing the in-memory cipher.
#[cfg(feature = "test-helpers")]
pub fn fail_next_restore_cipher_swap(data_dir: &std::path::Path) {
    features::operations::fail_next_restore_cipher_swap(data_dir);
}

#[doc(hidden)]
pub async fn run_schedule_pass(state: &Shared) -> anyhow::Result<()> {
    features::schedules::run_pass(state)
        .await
        .map_err(|error| anyhow::anyhow!(error.to_string()))
}

/// Holds the next schedule pass after it loads the due rows.
#[cfg(feature = "test-helpers")]
#[doc(hidden)]
pub fn arm_schedule_due_gate() {
    features::schedules::arm_due_gate();
}

/// Waits until a schedule pass has loaded the due rows and is holding.
#[cfg(feature = "test-helpers")]
#[doc(hidden)]
pub async fn wait_schedule_due_gate() {
    features::schedules::wait_due_gate().await;
}

/// Lets a held schedule pass continue.
#[cfg(feature = "test-helpers")]
#[doc(hidden)]
pub fn release_schedule_due_gate() {
    features::schedules::release_due_gate();
}

/// Holds the next schedule fire after it re-reads the due row.
#[cfg(feature = "test-helpers")]
#[doc(hidden)]
pub fn arm_schedule_reread_gate() {
    features::schedules::arm_start_gate();
}

/// Waits until a schedule fire has re-read the row and is holding.
#[cfg(feature = "test-helpers")]
#[doc(hidden)]
pub async fn wait_schedule_reread_gate() {
    features::schedules::wait_start_gate().await;
}

/// Lets a held schedule fire continue.
#[cfg(feature = "test-helpers")]
#[doc(hidden)]
pub fn release_schedule_reread_gate() {
    features::schedules::release_start_gate();
}

/// Makes the next claimed schedule fire fail before it starts.
#[cfg(feature = "test-helpers")]
#[doc(hidden)]
pub fn arm_schedule_claim_fail() {
    features::schedules::arm_claim_fail();
}

/// Writes `next_run_at` only when it still equals `expected_next_run_at`.
#[cfg(feature = "test-helpers")]
#[doc(hidden)]
pub fn advance_schedule_for_test(
    state: &Shared,
    id: &str,
    expected_next_run_at: &str,
    next_run_at: Option<&str>,
    occurrence_count: i64,
) -> Result<bool, ApiError> {
    state
        .store()
        .advance_schedule(id, expected_next_run_at, next_run_at, occurrence_count)
}

/// Shared process state. Cheap to clone because it is an `Arc`.
pub struct AppState {
    pub(crate) backend: Box<dyn Backend>,
    pub cfg: Config,
    pub(crate) cipher: Mutex<crypto::Cipher>,
    pub(crate) metrics: features::operations::Metrics,
    /// One backup or restore at a time. Take this before the database lock.
    pub(crate) maintenance: Mutex<()>,
    /// Serialises a launch with the start of a PostgreSQL migration. A launch
    /// holds this from the maintenance check through the job insert, and
    /// `start_migration` holds it from the busy check through the maintenance
    /// flag.
    pub(crate) migration: Mutex<features::operations::Runtime>,
    /// Test pause after the restore busy check.
    #[cfg(any(test, feature = "test-helpers"))]
    pub(crate) restore_pause: RestorePause,
    /// Test pause after restore enters maintenance.
    #[cfg(any(test, feature = "test-helpers"))]
    pub(crate) restore_enter_pause: RestorePause,
    /// Serialises a cache clear with the insertion of a new job, so the busy
    /// check cannot miss a launch that happens between the check and the
    /// delete.
    pub(crate) cache: Mutex<()>,
    pub(crate) procs: Mutex<HashMap<String, RunningProc>>,
    /// Event rows the backend refused to store, per job. The runner logs one
    /// warning when the job ends instead of one warning for each lost line.
    pub(crate) dropped_events: Mutex<HashMap<String, u64>>,
    pub(crate) output: features::jobs::JobOutput,
    /// Jobs whose later output is discarded. Set when cancel commits.
    pub(crate) canceled: Mutex<HashSet<String>>,
    /// One permit per running job. Every launch waits here before the runner
    /// marks the job running, so the extra jobs stay `pending`. The queue also
    /// caps how many of those permits one team may hold and hands a freed
    /// place to the oldest waiting job across teams.
    pub(crate) job_queue: features::jobs::queue::JobQueue,
    pub(crate) preflight: Mutex<Option<preflight::Report>>,
    pub(crate) runtime: RuntimeProbe,
    pub(crate) cache_probe: cacheinfo::CacheProbe,
    pub(crate) catalogs: i18n::Catalogs,
    pub(crate) workflow_poll: Mutex<Option<(Duration, u64)>>,
    pub(crate) inventory_cache: features::inventories::InventoryCache,
    /// Exclusive lock per git project id. Sync, checkout discard, and the job
    /// copy of that project take it, so one checkout is never updated while
    /// another task copies it. Different projects use different locks.
    pub(crate) checkout_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    #[cfg(feature = "test-helpers")]
    pub(crate) schedule_start_gate: Mutex<Option<ScheduleStartGate>>,
}

/// Holds a restore so a test can race a launch.
#[cfg(any(test, feature = "test-helpers"))]
#[derive(Default)]
pub(crate) struct RestorePause {
    state: Mutex<RestorePauseState>,
    ready: Condvar,
}

#[cfg(any(test, feature = "test-helpers"))]
#[derive(Default)]
struct RestorePauseState {
    armed: bool,
    paused: bool,
    released: bool,
}

#[cfg(any(test, feature = "test-helpers"))]
impl RestorePause {
    pub(crate) fn pause(&self) {
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        if !guard.armed {
            return;
        }
        guard.paused = true;
        self.ready.notify_all();
        while !guard.released {
            let Ok(next) = self.ready.wait(guard) else {
                return;
            };
            guard = next;
        }
        *guard = RestorePauseState::default();
    }

    fn arm(&self) {
        if let Ok(mut guard) = self.state.lock() {
            *guard = RestorePauseState {
                armed: true,
                paused: false,
                released: false,
            };
        }
    }

    fn wait_until_paused(&self, timeout: Duration) -> bool {
        let Ok(guard) = self.state.lock() else {
            return false;
        };
        let waited = self
            .ready
            .wait_timeout_while(guard, timeout, |state| !state.paused);
        waited.is_ok_and(|(state, _)| state.paused)
    }

    fn release(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.released = true;
            self.ready.notify_all();
        }
    }
}

const RUNTIME_TTL: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct RuntimeProbe {
    slot: Mutex<RuntimeMoment>,
}

#[derive(Default)]
struct RuntimeMoment {
    binary: Option<String>,
    checked: Option<Instant>,
    probing: bool,
}

impl RuntimeProbe {
    fn current(&self) -> (Option<String>, bool) {
        let Ok(mut slot) = self.slot.lock() else {
            return (None, false);
        };
        let fresh = slot.checked.is_some_and(|at| at.elapsed() < RUNTIME_TTL);
        if fresh || slot.probing {
            return (slot.binary.clone(), false);
        }
        slot.probing = true;
        (slot.binary.clone(), true)
    }

    fn record(&self, binary: Option<String>) {
        if let Ok(mut slot) = self.slot.lock() {
            slot.binary = binary;
            slot.checked = Some(Instant::now());
            slot.probing = false;
        }
    }
}

pub type Shared = Arc<AppState>;

/// Version from `Cargo.toml` at compile time.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Short git SHA recorded by the build in `KOREOGRAF_GIT_SHA`. Empty values
/// count as unset so builds without a checkout still work.
pub fn git_commit() -> Option<String> {
    std::env::var("KOREOGRAF_GIT_SHA")
        .ok()
        .filter(|value| !value.is_empty())
}

/// Build date recorded by the build in `KOREOGRAF_BUILT_AT`. Empty values
/// count as unset.
pub fn built_at() -> Option<String> {
    std::env::var("KOREOGRAF_BUILT_AT")
        .ok()
        .filter(|value| !value.is_empty())
}

/// JSON payload for `/api/version`. The commit is always present and falls
/// back to `unknown`; the build date appears only when the build recorded it.
pub fn version_payload() -> serde_json::Value {
    let mut payload = serde_json::json!({
        "version": version(),
        "commit": git_commit().unwrap_or_else(|| "unknown".to_string()),
    });
    if let Some(built) = built_at() {
        if let Some(object) = payload.as_object_mut() {
            object.insert("built".into(), serde_json::json!(built));
        }
    }
    payload
}

/// One line for `--version`. The commit and build date appear only when the
/// build recorded them, in parentheses after the version.
pub fn version_line() -> String {
    let mut details = Vec::new();
    if let Some(commit) = git_commit() {
        details.push(commit);
    }
    if let Some(built) = built_at() {
        details.push(format!("built {built}"));
    }
    if details.is_empty() {
        version().to_string()
    } else {
        format!("{} ({})", version(), details.join(", "))
    }
}

/// True when argv asks for [`version`]. The first value is the program name.
pub fn version_requested<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .skip(1)
        .any(|arg| arg.as_ref() == "--version")
}

/// True when argv asks for `doctor`. The first value is the program name.
pub fn doctor_requested<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().skip(1).any(|arg| arg.as_ref() == "doctor")
}

/// Print the runner preflight and return the process exit code.
pub async fn doctor() -> anyhow::Result<i32> {
    let cfg = Config::from_env()?;
    let mode = features::operations::configured_mode(&cfg);
    let report = preflight::check(mode, cfg.container_image).await;
    println!("{}", report.log_block());
    Ok(if report.ok() { 0 } else { 2 })
}

impl AppState {
    pub fn db(&self) -> Result<std::sync::MutexGuard<'_, Connection>, ApiError> {
        let conn = self.backend.sqlite().ok_or(ApiError::BackendUnavailable)?;
        conn.lock()
            .map_err(|_| ApiError::Internal("database lock is damaged".into()))
    }

    pub fn engine(&self) -> &'static str {
        self.backend.engine()
    }

    pub(crate) fn store(&self) -> &dyn Backend {
        self.backend.as_ref()
    }

    /// Fails jobs and workflow runs that a stopped process left unfinished.
    ///
    /// The backend updates the rows and appends the event line in one
    /// transaction. Memory from the old process is dropped afterwards so a
    /// later cancel or relaunch starts from the stored state.
    pub(crate) fn reconcile_interrupted(&self) -> Result<Interrupted, ApiError> {
        let interrupted = self
            .store()
            .reconcile_interrupted(features::jobs::store::RESTARTED_BEFORE_FINISH)?;
        if let Ok(mut canceled) = self.canceled.lock() {
            for id in &interrupted.job_ids {
                canceled.remove(id);
            }
        }
        if let Ok(mut procs) = self.procs.lock() {
            for id in &interrupted.job_ids {
                procs.remove(id);
            }
        }
        for id in &interrupted.job_ids {
            self.metrics.discard(id);
        }
        tracing::info!(
            jobs = interrupted.job_ids.len(),
            workflow_jobs = interrupted.workflow_jobs,
            "reconciled interrupted jobs"
        );
        Ok(interrupted)
    }

    /// Removes the log events and work directories of finished jobs past
    /// `KOREOGRAF_JOB_LOG_RETENTION_DAYS`. `0` leaves everything in place.
    pub fn prune_job_logs(&self) -> Result<(), ApiError> {
        features::jobs::prune_finished_job_logs(self)
    }

    /// Starts the background retention task. It prunes once now and then once
    /// a day. The server calls this after the port is bound.
    pub fn spawn_log_retention(self: &Shared) {
        features::jobs::spawn_log_retention(self.clone());
    }

    pub(crate) fn flush_job_output(&self, job_id: &str) {
        self.output.flush(self.store(), job_id);
    }

    pub(crate) fn flush_pending_job_output(&self, job_id: &str) {
        self.output.flush_pending(self.store(), job_id);
    }

    /// Counts one event row the backend refused to store. The runner reports
    /// the total once when the job ends, so a broken store cannot flood the
    /// log with one warning for each output line.
    pub(crate) fn note_dropped_event(&self, job_id: &str) {
        if let Ok(mut counts) = self.dropped_events.lock() {
            *counts.entry(job_id.to_string()).or_insert(0) += 1;
        }
    }

    /// Returns how many event rows the backend refused for the job and
    /// forgets the count.
    pub(crate) fn take_dropped_events(&self, job_id: &str) -> u64 {
        self.dropped_events
            .lock()
            .ok()
            .and_then(|mut counts| counts.remove(job_id))
            .unwrap_or(0)
    }

    /// Removes finished workflow runs and their nodes past
    /// `KOREOGRAF_WORKFLOW_RUN_RETENTION_DAYS`. `0` keeps everything.
    pub fn prune_workflow_runs(&self) -> Result<(), ApiError> {
        features::workflows::prune_finished_workflow_runs(self)
    }

    /// Starts the workflow-run retention task. It prunes once now and then
    /// once a day. The server calls this after the port is bound.
    pub fn spawn_workflow_run_retention(self: &Shared) {
        features::workflows::spawn_run_retention(self.clone());
    }

    /// Removes inbound webhook deliveries past
    /// `KOREOGRAF_HOOK_DELIVERY_RETENTION_DAYS` and rows beyond the newest
    /// 1000 of each team. `0` keeps everything.
    pub fn prune_hook_deliveries(&self) -> Result<(), ApiError> {
        features::workflows::prune_hook_deliveries(self)
    }

    /// Starts the hook delivery retention task. It prunes once now and then
    /// once a day. The server calls this after the port is bound.
    pub fn spawn_hook_delivery_retention(self: &Shared) {
        features::workflows::spawn_delivery_retention(self.clone());
    }

    pub(crate) fn preflight_report(&self) -> Option<preflight::Report> {
        self.preflight.lock().ok().and_then(|report| report.clone())
    }

    pub(crate) fn in_maintenance(&self) -> bool {
        self.maintenance_since().is_some()
    }

    pub(crate) fn migration_runtime(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, features::operations::Runtime>, ApiError> {
        self.migration
            .lock()
            .map_err(|_| ApiError::Internal("migration state is damaged".into()))
    }

    /// Waits for exclusive access to one project's git checkout.
    ///
    /// The map lock is held only while the per-project mutex is looked up.
    /// A poisoned map still yields the stored mutexes.
    pub(crate) async fn lock_project_checkout(
        &self,
        project_id: &str,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let slot = {
            let mut locks = match self.checkout_locks.lock() {
                Ok(locks) => locks,
                Err(poisoned) => poisoned.into_inner(),
            };
            locks
                .entry(project_id.to_string())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        slot.lock_owned().await
    }

    pub(crate) fn maintenance_since(&self) -> Option<String> {
        self.migration
            .lock()
            .ok()
            .and_then(|runtime| runtime.maintenance_since.clone())
    }

    pub(crate) fn begin_maintenance(&self) -> Result<(), ApiError> {
        let mut runtime = self
            .migration
            .lock()
            .map_err(|_| ApiError::Internal("migration state is damaged".into()))?;
        if runtime.maintenance_since.is_some() {
            return Err(ApiError::bad("maintenance_mode_is_active"));
        }
        runtime.maintenance_since = Some(db::now());
        runtime.maintenance_reason = Some("restore");
        Ok(())
    }

    pub(crate) fn end_maintenance(&self) {
        if let Ok(mut runtime) = self.migration.lock() {
            runtime.maintenance_since = None;
            runtime.maintenance_reason = None;
        }
    }

    pub(crate) fn maintenance_reason(&self) -> Option<&'static str> {
        self.migration.lock().ok().and_then(|runtime| {
            runtime.maintenance_since.as_ref()?;
            runtime.maintenance_reason
        })
    }

    pub(crate) fn set_preflight_report(&self, report: preflight::Report) {
        let runtime = if report.runtime.responding {
            report.runtime.binary.clone()
        } else {
            None
        };
        self.runtime.record(runtime);
        if let Ok(mut slot) = self.preflight.lock() {
            *slot = Some(report);
        }
    }

    pub(crate) fn runtime_binary(self: &Shared) -> Option<String> {
        let (binary, probe) = self.runtime.current();
        if probe {
            let state = self.clone();
            tokio::spawn(async move {
                let detected = runner::detect_runtime().await;
                state.runtime.record(detected);
            });
        }
        binary
    }

    pub(crate) fn encrypt(&self, plain: &str) -> Result<String, ApiError> {
        self.cipher
            .lock()
            .map_err(|_| ApiError::Internal("key lock is damaged".into()))?
            .encrypt(plain)
    }

    pub(crate) fn decrypt(&self, packed: &str) -> Result<String, ApiError> {
        self.cipher
            .lock()
            .map_err(|_| ApiError::Internal("key lock is damaged".into()))?
            .decrypt(packed)
    }

    /// Stores a credential an integration test could not create through the
    /// API, for example one whose address the current policy blocks.
    #[cfg(feature = "test-helpers")]
    pub fn store_credential_for_test(
        &self,
        team_id: &str,
        name: &str,
        kind: &str,
        secret: &serde_json::Value,
    ) -> Result<String, ApiError> {
        let id = uuid::Uuid::new_v4().to_string();
        let item = db::Credential {
            id: id.clone(),
            team_id: team_id.to_string(),
            name: name.to_string(),
            kind: kind.to_string(),
            secret_blob: self.encrypt(&secret.to_string())?,
            created_at: db::now(),
            auto: false,
            disabled: false,
        };
        self.store().insert_credential(&item)?;
        Ok(id)
    }

    #[cfg(feature = "test-helpers")]
    pub fn set_workflow_status_for_test(
        &self,
        id: &str,
        status: &str,
        finish: bool,
    ) -> Result<bool, ApiError> {
        self.store().set_workflow_status(id, status, finish)
    }

    #[cfg(feature = "test-helpers")]
    pub fn set_workflow_node_for_test(
        &self,
        workflow_job_id: &str,
        node_id: &str,
        phase: &str,
        job_id: Option<&str>,
    ) -> Result<(), ApiError> {
        self.store()
            .set_workflow_node(workflow_job_id, node_id, phase, job_id)
    }

    #[cfg(feature = "test-helpers")]
    pub fn set_workflow_poll_for_test(&self, interval: Duration, limit: u64) {
        if let Ok(mut poll) = self.workflow_poll.lock() {
            *poll = Some((interval, limit));
        }
    }

    #[cfg(feature = "test-helpers")]
    pub fn record_host_result_for_test(
        &self,
        job_id: &str,
        team_id: &str,
        inventory_id: Option<&str>,
        host: &str,
        result: &str,
        at: &str,
    ) -> Result<(), ApiError> {
        let run = db::HostRun {
            host: host.to_string(),
            playbook: "site.yml".to_string(),
            role: "common".to_string(),
            result: result.to_string(),
            ok: 1,
            changed: 0,
            failed: u64::from(result == "failed"),
            unreachable: u64::from(result == "unreachable"),
            skipped: 0,
        };
        self.store()
            .insert_host_results(job_id, team_id, inventory_id, &[run], at)
    }

    pub(crate) fn replace_cipher(&self, cipher: crypto::Cipher) -> Result<(), ApiError> {
        let mut guard = self
            .cipher
            .lock()
            .map_err(|_| ApiError::Internal("key lock is damaged".into()))?;
        *guard = cipher;
        Ok(())
    }
}

/// Open the database, load the encryption key, and seed the demo once.
pub fn boot(cfg: Config) -> anyhow::Result<Shared> {
    boot_with(cfg, DatabaseConfig::Sqlite)
}

pub fn boot_with(mut cfg: Config, database: DatabaseConfig) -> anyhow::Result<Shared> {
    std::fs::create_dir_all(&cfg.data_dir)?;
    // A relative data directory would be resolved again from the job work
    // directory. Local runs then miss wrapper.sh and the other job files.
    cfg.data_dir = std::path::absolute(&cfg.data_dir)?;
    crate::http::warn_public_urls(&cfg);
    crate::features::mail::warn_plain(&cfg);
    runner::scrub_job_dirs(&cfg.data_dir);
    let catalogs = i18n::load(&cfg.web_dir)?;
    let backend = backend::open(&database, &cfg.data_dir)?;
    let cipher = crypto::load_cipher(&cfg.data_dir, backend.has_encrypted_secrets()?)?;
    seed::seed(backend.as_ref(), &cfg)?;
    cfg.admin_password = None;
    let global_slots = config::effective_max_concurrent_jobs(cfg.max_concurrent_jobs);
    let per_team_slots = config::team_limit_within_global(
        global_slots,
        config::effective_max_concurrent_jobs_per_team(cfg.max_concurrent_jobs_per_team),
    );
    let job_queue = features::jobs::queue::JobQueue::new(global_slots, per_team_slots);
    let state = Arc::new(AppState {
        backend,
        cfg,
        cipher: Mutex::new(cipher),
        metrics: features::operations::Metrics::new(),
        maintenance: Mutex::new(()),
        migration: Mutex::new(features::operations::Runtime::default()),
        #[cfg(any(test, feature = "test-helpers"))]
        restore_pause: RestorePause::default(),
        #[cfg(any(test, feature = "test-helpers"))]
        restore_enter_pause: RestorePause::default(),
        cache: Mutex::new(()),
        procs: Mutex::new(HashMap::new()),
        dropped_events: Mutex::new(HashMap::new()),
        output: features::jobs::JobOutput::new(),
        canceled: Mutex::new(HashSet::new()),
        job_queue,
        preflight: Mutex::new(None),
        runtime: RuntimeProbe::default(),
        cache_probe: cacheinfo::CacheProbe::default(),
        catalogs,
        workflow_poll: Mutex::new(None),
        inventory_cache: features::inventories::InventoryCache::default(),
        checkout_locks: Mutex::new(HashMap::new()),
        #[cfg(feature = "test-helpers")]
        schedule_start_gate: Mutex::new(None),
    });
    // No runner exists before the port opens, so anything still pending or
    // running belongs to the previous process.
    let interrupted = state.reconcile_interrupted()?;
    for id in &interrupted.job_ids {
        crate::features::mail::notify_job(&state, id);
    }
    for id in &interrupted.workflow_run_ids {
        crate::features::mail::notify_workflow(&state, id);
    }
    if state.engine() == "sqlite" {
        features::credentials::backfill_netbox_urls(&state)?;
    }
    Ok(state)
}

/// Bind the HTTP server and serve until it stops.
pub async fn serve(cfg: Config) -> anyhow::Result<()> {
    let (database, _data_lock) = prepare_storage(&cfg)?;
    let state = boot_with(cfg, database)?;
    let mode = runner_mode(&state);
    let report = preflight::check(mode, state.cfg.container_image).await;
    tracing::info!("{}", report.log_block());
    state.set_preflight_report(report);
    features::schedules::spawn(state.clone()).await;
    let app = router(state.clone());
    let listener = tokio::net::TcpListener::bind(&state.cfg.bind).await?;
    // The first retention pass can touch a large history. Start it only once
    // the port is open so it cannot delay the first request.
    state.spawn_log_retention();
    state.spawn_workflow_run_retention();
    state.spawn_hook_delivery_retention();
    log_readiness(&state);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}

fn prepare_storage(cfg: &Config) -> anyhow::Result<(DatabaseConfig, std::fs::File)> {
    let database = database_from_env().map_err(anyhow::Error::msg)?;
    tracing::info!(
        engine = database.engine(),
        target = %database.target(),
        "database backend"
    );
    if let Err(error) = tls::validate_company_cas() {
        tracing::error!(%error, "Company CA directory is invalid");
        return Err(anyhow::Error::msg(error));
    }
    let data_dir = std::path::absolute(&cfg.data_dir)?;
    std::fs::create_dir_all(&data_dir)?;
    let lock = datalock::lock_data_directory(&data_dir)?;
    if database.engine() == "sqlite" {
        features::operations::prepare(cfg)?;
    }
    Ok((database, lock))
}

fn runner_mode(state: &Shared) -> RunnerMode {
    match features::operations::load(state) {
        Ok(effective) => {
            tls::warn_directory(&effective.ldap);
            effective.runner
        }
        Err(_) => state.cfg.runner,
    }
}

fn log_readiness(state: &Shared) {
    let bind = &state.cfg.bind;
    let data_dir = state.cfg.data_dir.display().to_string();
    if state.cfg.mcp {
        tracing::info!("MCP over HTTP is enabled at POST /mcp");
    } else {
        tracing::info!("MCP over HTTP is disabled");
    }
    tracing::info!(%bind, %data_dir, "Koreograf is ready");
}

/// Axum router, including the API and the browser UI.
pub fn router(state: Shared) -> axum::Router {
    http::router(state)
}

#[cfg(test)]
mod version_tests {
    #![allow(
        clippy::indexing_slicing,
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        reason = "test modules use fixed fixture indices and long arrange blocks"
    )]
    use super::{built_at, git_commit, version, version_line, version_payload, version_requested};

    #[test]
    fn the_version_flag_is_the_long_option_after_the_program_name() {
        assert!(version_requested(["koreograf", "--version"]));
        assert!(version_requested([
            "koreograf",
            "--bind",
            "127.0.0.1:9",
            "--version"
        ]));
        assert!(!version_requested(["koreograf"]));
        assert!(!version_requested(["koreograf", "--help"]));
        assert!(!version_requested(["koreograf", "--versioned"]));
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
    }

    // The tests in this module share the process environment, so they run as
    // one ordered sequence instead of parallel threads.
    #[test]
    fn the_version_reports_the_build_information_from_the_environment() {
        std::env::remove_var("KOREOGRAF_GIT_SHA");
        std::env::remove_var("KOREOGRAF_BUILT_AT");
        assert!(git_commit().is_none());
        assert!(built_at().is_none());
        let payload = version_payload();
        assert_eq!(payload["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(payload["commit"], "unknown");
        assert!(payload.get("built").is_none());
        assert_eq!(version_line(), env!("CARGO_PKG_VERSION"));

        std::env::set_var("KOREOGRAF_GIT_SHA", "");
        std::env::set_var("KOREOGRAF_BUILT_AT", "");
        assert_eq!(version_payload()["commit"], "unknown");
        assert_eq!(version_line(), env!("CARGO_PKG_VERSION"));

        std::env::set_var("KOREOGRAF_GIT_SHA", "4cf8792");
        std::env::set_var("KOREOGRAF_BUILT_AT", "2026-10-28");
        let payload = version_payload();
        assert_eq!(payload["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(payload["commit"], "4cf8792");
        assert_eq!(payload["built"], "2026-10-28");
        assert_eq!(
            version_line(),
            format!("{} (4cf8792, built 2026-10-28)", env!("CARGO_PKG_VERSION"))
        );

        std::env::remove_var("KOREOGRAF_BUILT_AT");
        assert_eq!(
            version_line(),
            format!("{} (4cf8792)", env!("CARGO_PKG_VERSION"))
        );
        std::env::remove_var("KOREOGRAF_GIT_SHA");
        std::env::set_var("KOREOGRAF_BUILT_AT", "2026-10-28");
        assert_eq!(
            version_line(),
            format!("{} (built 2026-10-28)", env!("CARGO_PKG_VERSION"))
        );
        std::env::remove_var("KOREOGRAF_BUILT_AT");
    }
}
