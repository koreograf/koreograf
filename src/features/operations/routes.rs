use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, FailedToBufferBody};
use axum::extract::{DefaultBodyLimit, OriginalUri, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Span, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::model::{
    CheckResult, Effective, LlmWrite, MigrationStatus, PendingTarget, Runtime, SettingsWrite,
};
use super::service::{save, view};
use crate::cacheinfo::{self, CacheEntry};
use crate::db::{self, Delivery};
use crate::error::{ApiError, ApiJson, AppResult};
use crate::features::activity;
use crate::features::identity as auth;
use crate::features::identity::{AuthUser, Role};
use crate::features::jobs::store::{DashboardActivity, GlanceHosts, GlanceJobs};
use crate::features::workflows::store::GlanceWorkflowRuns;
use crate::http::{gate, team_header};
use crate::preflight;
use crate::runner;
use crate::Shared;

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/settings", get(get_settings).put(put_settings))
        .route("/overview", get(overview))
        .route("/dashboard", get(dashboard))
        .route("/runner", get(runner_status))
        .route("/runner/preflight", get(runner_preflight))
        .route("/cache", get(cache).delete(clear_cache))
        .route("/cache/entries", get(cache_entries))
        .route("/cache/entries/{*path}", delete(delete_cache_entry))
        .route("/plugins", get(plugins))
        .merge(admin_routes())
}

#[derive(Serialize)]
pub(super) struct SettingsResponse {
    source: String,
    ldap: LdapSettingsResponse,
    proxy: ProxySettingsResponse,
    runner: String,
    job_timeout_secs: u64,
    job_output_lines: u64,
    default_environment_ansible: String,
    default_environment_opentofu: String,
    default_environment_shell: String,
    llm: LlmSettingsResponse,
}

#[derive(Serialize)]
pub(super) struct LdapSettingsResponse {
    url: String,
    mode: String,
    bind_dn: String,
    bind_password_set: bool,
    user_base: String,
    user_filter: String,
    username_attr: String,
    group_attr: String,
    group_base: String,
    starttls: bool,
    tls_insecure: bool,
}

#[derive(Serialize)]
pub(super) struct ProxySettingsResponse {
    url: String,
    username: String,
    password_set: bool,
    no_proxy: String,
    unsupported_env: bool,
}

#[derive(Serialize)]
pub(super) struct LlmSettingsResponse {
    enabled: bool,
    provider: String,
    base_url: String,
    model: String,
    api_key_set: bool,
}

impl From<&Effective> for SettingsResponse {
    fn from(effective: &Effective) -> Self {
        Self {
            source: if effective.saved { "saved" } else { "env" }.to_string(),
            ldap: LdapSettingsResponse {
                url: effective.ldap.url.clone(),
                mode: effective.ldap.mode.clone(),
                bind_dn: effective.ldap.bind_dn.clone(),
                bind_password_set: !effective.ldap.bind_password.is_empty(),
                user_base: effective.ldap.user_base.clone(),
                user_filter: effective.ldap.user_filter.clone(),
                username_attr: effective.ldap.username_attr.clone(),
                group_attr: effective.ldap.group_attr.clone(),
                group_base: effective.ldap.group_base.clone(),
                starttls: effective.ldap.starttls,
                tls_insecure: effective.ldap.tls_insecure,
            },
            proxy: ProxySettingsResponse {
                url: effective.proxy.url.clone(),
                username: effective.proxy.username.clone(),
                password_set: !effective.proxy.password.is_empty(),
                no_proxy: effective.proxy.no_proxy.clone(),
                unsupported_env: effective.unsupported_proxy,
            },
            runner: effective.runner.as_str().to_string(),
            job_timeout_secs: effective.job_timeout_secs,
            job_output_lines: effective.job_output_lines,
            default_environment_ansible: effective.default_environment_ansible.clone(),
            default_environment_opentofu: effective.default_environment_opentofu.clone(),
            default_environment_shell: effective.default_environment_shell.clone(),
            llm: LlmSettingsResponse {
                enabled: effective.llm_enabled,
                provider: effective.llm_provider.as_str().to_string(),
                base_url: effective.llm_url.clone(),
                model: effective.llm_model.clone(),
                api_key_set: !effective.llm_api_key.is_empty(),
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SettingsBody {
    #[serde(default, rename = "source")]
    _source: Option<Value>,
    #[serde(default)]
    reset: bool,
    ldap: Option<LdapBody>,
    proxy: Option<ProxyBody>,
    runner: Option<String>,
    job_timeout_secs: Option<u64>,
    #[serde(default)]
    job_output_lines: u64,
    #[serde(default)]
    default_environment_ansible: String,
    #[serde(default)]
    default_environment_opentofu: String,
    #[serde(default)]
    default_environment_shell: String,
    #[serde(default)]
    clear: Vec<String>,
    llm: Option<LlmBody>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct LlmBody {
    #[serde(default, rename = "api_key_set")]
    _api_key_set: Option<Value>,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    provider: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    api_key: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct LdapBody {
    #[serde(default, rename = "bind_password_set")]
    _bind_password_set: Option<Value>,
    #[serde(default)]
    url: String,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    bind_dn: String,
    #[serde(default)]
    bind_password: String,
    #[serde(default)]
    user_base: String,
    #[serde(default)]
    user_filter: String,
    #[serde(default)]
    username_attr: String,
    #[serde(default)]
    group_attr: String,
    #[serde(default)]
    group_base: String,
    #[serde(default)]
    starttls: bool,
    #[serde(default)]
    tls_insecure: bool,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct ProxyBody {
    #[serde(default, rename = "password_set")]
    _password_set: Option<Value>,
    #[serde(default, rename = "unsupported_env")]
    _unsupported_env: Option<Value>,
    #[serde(default)]
    url: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    no_proxy: String,
}

pub async fn get_settings(
    State(state): State<Shared>,
    user: AuthUser,
) -> AppResult<Json<SettingsResponse>> {
    admin(&user)?;
    Ok(Json(SettingsResponse::from(&view(&state)?)))
}

pub async fn put_settings(
    State(state): State<Shared>,
    user: AuthUser,
    ApiJson(body): ApiJson<SettingsBody>,
) -> AppResult<Json<SettingsResponse>> {
    admin(&user)?;
    if !body.reset {
        check_complete(&body)?;
    }
    let ldap = body.ldap.unwrap_or_default();
    let proxy = body.proxy.unwrap_or_default();
    let clear_ldap_password = body.clear.iter().any(|item| item == "ldap_bind_password");
    let clear_proxy_password = body.clear.iter().any(|item| item == "proxy_password");
    let clear_api_key = body.clear.iter().any(|item| item == "llm_api_key");
    let llm = body.llm.map(|llm| LlmWrite {
        enabled: llm.enabled,
        provider: llm.provider,
        base_url: llm.base_url,
        model: llm.model,
        api_key: llm.api_key,
        clear_api_key,
    });
    let write = SettingsWrite {
        ldap_url: ldap.url,
        ldap_mode: ldap.mode,
        ldap_bind_dn: ldap.bind_dn,
        ldap_bind_password: ldap.bind_password,
        ldap_user_base: ldap.user_base,
        ldap_user_filter: ldap.user_filter,
        ldap_username_attr: ldap.username_attr,
        ldap_group_attr: ldap.group_attr,
        ldap_group_base: ldap.group_base,
        ldap_starttls: ldap.starttls,
        ldap_tls_insecure: ldap.tls_insecure,
        proxy_url: proxy.url,
        proxy_username: proxy.username,
        proxy_password: proxy.password,
        proxy_no_proxy: proxy.no_proxy,
        runner: body.runner.unwrap_or_default(),
        job_timeout_secs: body.job_timeout_secs.unwrap_or_default(),
        job_output_lines: body.job_output_lines,
        default_environment_ansible: body.default_environment_ansible,
        default_environment_opentofu: body.default_environment_opentofu,
        default_environment_shell: body.default_environment_shell,
        clear_ldap_password,
        clear_proxy_password,
        llm,
        reset: body.reset,
    };
    Ok(Json(SettingsResponse::from(&save(&state, &write)?)))
}

fn check_complete(body: &SettingsBody) -> AppResult<()> {
    let mut missing = Vec::new();
    if body.ldap.is_none() {
        missing.push("ldap");
    }
    if body.proxy.is_none() {
        missing.push("proxy");
    }
    if body.runner.as_deref().unwrap_or("").trim().is_empty() {
        missing.push("runner");
    }
    if body.job_timeout_secs.is_none() {
        missing.push("job_timeout_secs");
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(ApiError::bad_vars(
            "the_settings_body_is_incomplete",
            [("fields", missing.join(", "))],
        ))
    }
}

#[derive(Default, Deserialize)]
pub struct DashboardQuery {
    #[serde(default)]
    days: String,
    #[serde(default)]
    tz: String,
    #[serde(default)]
    timezone: String,
}

#[derive(Serialize)]
pub(super) struct RunnerStatusResponse {
    runner_mode: &'static str,
    local_jobs: &'static str,
    runtime: Option<String>,
    container_image: bool,
    local_tools: LocalToolsResponse,
    default_environment_ansible: String,
    default_environment_opentofu: String,
    default_environment_shell: String,
}

#[derive(Serialize)]
struct LocalToolsResponse {
    ansible: bool,
    opentofu: bool,
    shell: bool,
}

#[derive(Serialize)]
pub(super) struct PreflightResponse {
    mode: &'static str,
    container_image: bool,
    ok: bool,
    tools: Vec<preflight::ToolStatus>,
    runtime: preflight::RuntimeStatus,
    missing: Vec<preflight::Missing>,
    messages: Vec<String>,
}

impl PreflightResponse {
    fn new(report: &preflight::Report) -> Self {
        Self {
            mode: report.mode,
            container_image: report.container_image,
            ok: report.ok(),
            tools: report.tools.clone(),
            runtime: report.runtime.clone(),
            missing: report.missing.clone(),
            messages: report.messages(),
        }
    }
}

#[derive(Serialize)]
pub(super) struct OverviewResponse {
    runner_mode: &'static str,
    runtime: Option<String>,
    preflight: Option<PreflightResponse>,
    import: Option<Value>,
    ldap: bool,
    cache_bytes: u64,
    jobs: Vec<Value>,
    deliveries: Vec<Delivery>,
    workflow_id: Option<String>,
    workflow_name: Option<String>,
    hook_id: Option<String>,
    hook_name: Option<String>,
    glance: OverviewGlance,
    counts: OverviewCounts,
}

/// Team-scoped totals the browser needs for the onboarding steps. They count
/// the rows the overview already reads; no list endpoint is called again.
#[derive(Serialize)]
struct OverviewCounts {
    projects: u64,
    inventories: u64,
    templates: u64,
}

/// Rows the dashboard reads from the database. `jobs`, `glance-*` and
/// `host_results` stay scoped by the request team; the global running count is
/// the one instance-wide number and it is documented as such in the UI.
#[derive(Serialize)]
struct OverviewGlance {
    jobs: GlanceJobSummary,
    concurrency: GlanceConcurrency,
    schedules: GlanceScheduleSummary,
    hosts: GlanceHostSummary,
    syncs: GlanceSyncSummary,
    workflows: GlanceWorkflowSummary,
    recent_templates: Vec<GlanceTemplate>,
}

#[derive(Serialize)]
struct GlanceTemplate {
    id: String,
    name: String,
    tool: String,
    last_launched_at: Option<String>,
}

#[derive(Serialize)]
struct GlanceJobSummary {
    running: u64,
    pending: u64,
    oldest_pending_at: Option<String>,
    failed_24h: u64,
    successful_24h: u64,
    finished_24h: u64,
    items: Vec<GlanceJob>,
    failed_items: Vec<GlanceJob>,
}

#[derive(Serialize)]
struct GlanceJob {
    id: String,
    name: String,
    status: String,
    tool: String,
    created_at: String,
    finished_at: Option<String>,
}

#[derive(Serialize)]
struct GlanceConcurrency {
    team_running: u64,
    team_limit: u64,
    global_running: u64,
    global_limit: u64,
}

#[derive(Serialize)]
struct GlanceScheduleSummary {
    next_run_at: Option<String>,
    missed_count: u64,
    items: Vec<GlanceSchedule>,
}

#[derive(Serialize)]
struct GlanceSchedule {
    id: String,
    name: String,
    target_name: String,
    next_run_at: Option<String>,
    missed_at: Option<String>,
}

#[derive(Serialize)]
struct GlanceHostSummary {
    failed: u64,
    stale: u64,
    stale_after_days: u64,
    items: Vec<GlanceHost>,
}

#[derive(Serialize)]
struct GlanceHost {
    inventory_id: String,
    inventory_name: String,
    host: String,
    result: String,
    ts: String,
}

#[derive(Serialize)]
struct GlanceSyncSummary {
    projects: Vec<GlanceSync>,
    inventories: Vec<GlanceSync>,
}

#[derive(Serialize)]
struct GlanceSync {
    id: String,
    name: String,
    kind: String,
    last_sync_at: String,
}

#[derive(Serialize)]
struct GlanceWorkflowSummary {
    running: u64,
    failed: u64,
    failed_window_hours: u64,
    items: Vec<GlanceWorkflowRun>,
}

#[derive(Serialize)]
struct GlanceWorkflowRun {
    id: String,
    workflow_id: Option<String>,
    name: String,
    status: String,
    created_at: String,
    finished_at: Option<String>,
}

#[derive(Serialize)]
pub(super) struct DashboardResponse {
    range_days: i64,
    timezone: String,
    from: String,
    to: String,
    series: Vec<DashboardSeriesResponse>,
    totals: DashboardTotalsResponse,
    by_template: Vec<DashboardTemplateResponse>,
    cache: DashboardCacheResponse,
}

#[derive(Serialize)]
struct DashboardSeriesResponse {
    date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    hour: Option<u32>,
    started: u64,
    successful: u64,
    failed: u64,
    canceled: u64,
}

#[derive(Serialize)]
struct DashboardTotalsResponse {
    started: u64,
    finished: u64,
    successful: u64,
    failed: u64,
    canceled: u64,
    mean_duration: u64,
}

#[derive(Serialize)]
struct DashboardTemplateResponse {
    name: String,
    runs: u64,
    failed: u64,
    avg_duration: u64,
}

#[derive(Serialize)]
struct DashboardCacheResponse {
    collections: usize,
    roles: usize,
    tofu_bytes: u64,
}

#[derive(Serialize)]
pub(super) struct CacheResponse {
    collections_bytes: u64,
    roles_bytes: u64,
    tofu_bytes: u64,
    collections: Vec<CacheEntry>,
    roles: Vec<CacheEntry>,
    note: &'static str,
}

#[derive(Serialize)]
pub(super) struct CacheEntriesResponse {
    entries: Vec<cacheinfo::CacheItem>,
    note: &'static str,
    refreshing: bool,
}

#[derive(Serialize)]
pub(super) struct PluginResponse {
    id: &'static str,
    summary: &'static str,
}

#[derive(Serialize)]
#[serde(transparent)]
pub(super) struct PluginListResponse(Vec<PluginResponse>);

pub async fn runner_status(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<Json<RunnerStatusResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    // The probe awaits. Load settings only after it returns.
    let effective = super::service::load(&state)?;
    let report = crate::preflight::check(effective.runner, state.cfg.container_image).await;
    let runtime = if report.runtime.responding {
        report.runtime.binary.clone()
    } else {
        None
    };
    Ok(Json(RunnerStatusResponse {
        runner_mode: effective.runner.as_str(),
        local_jobs: state.cfg.local_jobs.as_str(),
        runtime,
        container_image: report.container_image,
        local_tools: LocalToolsResponse {
            ansible: report.tool_ready("ansible"),
            opentofu: report.tool_ready("opentofu"),
            shell: report.tool_ready("shell"),
        },
        default_environment_ansible: effective.default_environment_ansible,
        default_environment_opentofu: effective.default_environment_opentofu,
        default_environment_shell: effective.default_environment_shell,
    }))
}

pub async fn runner_preflight(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<Json<PreflightResponse>> {
    if !user.is_admin {
        return Err(ApiError::Forbidden);
    }
    auth::reject_read_only_token(&state, &headers)?;
    let effective = super::service::load(&state)?;
    let report = crate::preflight::check(effective.runner, state.cfg.container_image).await;
    let response = PreflightResponse::new(&report);
    state.set_preflight_report(report);
    Ok(Json(response))
}

pub async fn overview(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<Json<OverviewResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let effective = super::service::load(&state)?;
    let runtime = state.runtime_binary();
    let preflight = if user.is_admin {
        state.preflight_report()
    } else {
        None
    };
    let jobs = state.store().recent_jobs(&team, 8)?;
    let redact = crate::features::identity::team_role(state.store(), &user, &team, Role::Viewer)?
        == Role::Viewer;
    let deliveries = state.store().list_deliveries(&team, 8)?;
    // The workflow and hook fields stay in the response for API clients and
    // the webhook test button. The overview tiles no longer render them.
    let workflow = state.store().first_workflow(&team)?;
    let hook = state.store().first_hook(&team)?;
    let cache = state.cache_probe.totals(&state.cfg.data_dir, &team).await;
    let import = if user.is_admin {
        state.store().import_report()?
    } else {
        None
    };
    let (glance, counts) = overview_glance(&state, &team)?;
    Ok(Json(OverviewResponse {
        runner_mode: effective.runner.as_str(),
        runtime,
        preflight: preflight.as_ref().map(PreflightResponse::new),
        import,
        ldap: effective.directory().is_some(),
        cache_bytes: cache.collections_bytes + cache.roles_bytes + cache.tofu_bytes,
        jobs: jobs
            .iter()
            .map(|job| crate::http::job_json(job, None, redact))
            .collect(),
        deliveries,
        workflow_id: workflow.as_ref().map(|item| item.id.clone()),
        workflow_name: workflow.as_ref().map(|item| item.name.clone()),
        hook_id: hook.as_ref().map(|item| item.id.clone()),
        hook_name: hook.as_ref().map(|item| item.name.clone()),
        glance,
        counts,
    }))
}

/// The stale-host threshold. A host is stale when its latest `host_results`
/// row is older than this many days; the dashboard spells the number out.
const HOST_STALE_AFTER_DAYS: i64 = 7;

/// A failed workflow run counts as recent for this long after it finished.
const WORKFLOW_FAILED_WINDOW_HOURS: i64 = 24;

/// Failed, canceled, and successful jobs count toward the overview tiles and
/// the attention list for this long after they finished.
const JOB_ATTENTION_WINDOW_HOURS: i64 = 24;

/// The quick launch card shows at most five templates.
const RECENT_TEMPLATE_LIMIT: usize = 5;

/// Below this many launched templates the card also offers the team's newest
/// templates, so a new team still gets a useful picker.
const RECENT_TEMPLATE_MIN: usize = 3;

/// A finished job counts as a launch for the quick launch card this far back.
const RECENT_TEMPLATE_WINDOW_DAYS: i64 = 30;

/// Distinct templates from the team's recent finished jobs, newest launch
/// first. When those are fewer than three, fresh team templates fill the card.
fn overview_recent_templates(
    state: &Shared,
    team: &str,
    templates: &[db::Template],
) -> AppResult<Vec<GlanceTemplate>> {
    let cutoff = days_before(RECENT_TEMPLATE_WINDOW_DAYS);
    let mut items: Vec<GlanceTemplate> = state
        .store()
        .recent_launched_templates(team, &cutoff, RECENT_TEMPLATE_LIMIT as i64)?
        .into_iter()
        .map(|item| GlanceTemplate {
            id: item.id,
            name: item.name,
            tool: item.tool,
            last_launched_at: Some(item.last_launched_at),
        })
        .collect();
    if items.len() >= RECENT_TEMPLATE_MIN {
        return Ok(items);
    }
    let mut fresh: Vec<&db::Template> = templates.iter().collect();
    fresh.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    for template in fresh {
        if items.len() >= RECENT_TEMPLATE_LIMIT {
            break;
        }
        if items.iter().any(|item| item.id == template.id) {
            continue;
        }
        items.push(GlanceTemplate {
            id: template.id.clone(),
            name: template.name.clone(),
            tool: template.tool.clone(),
            last_launched_at: None,
        });
    }
    Ok(items)
}

fn utc_stamp(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn utc_before(span: SignedDuration) -> String {
    let now = Timestamp::now();
    now.checked_sub(span)
        .map_or_else(|_| utc_stamp(now), utc_stamp)
}

fn days_before(days: i64) -> String {
    utc_before(SignedDuration::from_hours(days.saturating_mul(24)))
}

fn rows(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn glance_job(job: db::Job) -> GlanceJob {
    GlanceJob {
        id: job.id,
        name: job.name,
        status: job.status,
        tool: job.tool,
        created_at: job.created_at,
        finished_at: job.finished_at,
    }
}

fn overview_glance(state: &Shared, team: &str) -> AppResult<(OverviewGlance, OverviewCounts)> {
    let cutoff = days_before(HOST_STALE_AFTER_DAYS);
    let failed_cutoff = utc_before(SignedDuration::from_hours(WORKFLOW_FAILED_WINDOW_HOURS));
    let job_cutoff = utc_before(SignedDuration::from_hours(JOB_ATTENTION_WINDOW_HOURS));
    let jobs = state.store().glance_jobs(team, &job_cutoff, 8)?;
    let running = jobs.running;
    let global_running = jobs.global_running;
    let hosts = state.store().glance_hosts(team, &cutoff, 8)?;
    let schedules = state.store().list_team_schedules(team)?;
    let projects = state.store().list_projects(team)?;
    let inventory_count = state.store().count_inventories(team)?;
    let inventories = state.store().failed_inventory_syncs(team)?;
    let templates = state.store().list_templates(team)?;
    let counts = OverviewCounts {
        projects: rows(i64::try_from(projects.len()).unwrap_or(i64::MAX)),
        inventories: rows(inventory_count),
        templates: rows(i64::try_from(templates.len()).unwrap_or(i64::MAX)),
    };
    let workflows = state
        .store()
        .glance_workflow_runs(team, &failed_cutoff, 10)?;
    let (global_limit, team_limit) = concurrency_limits(state);
    let recent_templates = overview_recent_templates(state, team, &templates)?;
    Ok((
        OverviewGlance {
            jobs: glance_job_summary(jobs),
            concurrency: glance_concurrency(running, global_running, global_limit, team_limit),
            schedules: glance_schedules(&schedules),
            hosts: glance_hosts(hosts),
            syncs: glance_syncs(projects, inventories),
            workflows: glance_workflows(&workflows),
            recent_templates,
        },
        counts,
    ))
}

fn concurrency_limits(state: &Shared) -> (usize, usize) {
    let global = crate::config::effective_max_concurrent_jobs(state.cfg.max_concurrent_jobs);
    let team = crate::config::effective_max_concurrent_jobs_per_team(
        state.cfg.max_concurrent_jobs_per_team,
    )
    .min(global);
    (global, team)
}

fn glance_job_summary(jobs: GlanceJobs) -> GlanceJobSummary {
    GlanceJobSummary {
        running: rows(jobs.running),
        pending: rows(jobs.pending),
        oldest_pending_at: jobs.oldest_pending_at,
        failed_24h: rows(jobs.failed_24h),
        successful_24h: rows(jobs.successful_24h),
        finished_24h: rows(jobs.finished_24h),
        items: jobs.items.into_iter().map(glance_job).collect(),
        failed_items: jobs.failed_items.into_iter().map(glance_job).collect(),
    }
}

fn glance_concurrency(
    running: i64,
    global_running: i64,
    global_limit: usize,
    team_limit: usize,
) -> GlanceConcurrency {
    GlanceConcurrency {
        team_running: rows(running),
        team_limit: rows(i64::try_from(team_limit).unwrap_or(i64::MAX)),
        global_running: rows(global_running),
        global_limit: rows(i64::try_from(global_limit).unwrap_or(i64::MAX)),
    }
}

fn glance_schedules(schedules: &[(db::Schedule, String)]) -> GlanceScheduleSummary {
    let mut missed: Vec<&(db::Schedule, String)> = schedules
        .iter()
        .filter(|(item, _)| item.missed_at.is_some())
        .collect();
    missed.sort_by(|a, b| b.0.missed_at.cmp(&a.0.missed_at));
    let mut upcoming: Vec<&(db::Schedule, String)> = schedules
        .iter()
        .filter(|(item, _)| item.enabled && item.next_run_at.is_some())
        .collect();
    upcoming.sort_by(|a, b| a.0.next_run_at.cmp(&b.0.next_run_at));
    let next_run_at = upcoming
        .first()
        .and_then(|(item, _)| item.next_run_at.clone());
    let missed_count = rows(i64::try_from(missed.len()).unwrap_or(i64::MAX));
    let mut items: Vec<GlanceSchedule> = Vec::new();
    for (item, target_name) in missed.iter().take(5).chain(upcoming.iter().take(5)) {
        if items.len() >= 8 || items.iter().any(|entry| entry.id == item.id) {
            continue;
        }
        items.push(GlanceSchedule {
            id: item.id.clone(),
            name: item.name.clone(),
            target_name: target_name.clone(),
            next_run_at: item.next_run_at.clone(),
            missed_at: item.missed_at.clone(),
        });
    }
    GlanceScheduleSummary {
        next_run_at,
        missed_count,
        items,
    }
}

fn glance_hosts(hosts: GlanceHosts) -> GlanceHostSummary {
    GlanceHostSummary {
        failed: rows(hosts.failed),
        stale: rows(hosts.stale),
        stale_after_days: rows(HOST_STALE_AFTER_DAYS),
        items: hosts
            .items
            .into_iter()
            .map(|host| GlanceHost {
                inventory_id: host.inventory_id,
                inventory_name: host.inventory_name,
                host: host.host,
                result: host.result,
                ts: host.ts,
            })
            .collect(),
    }
}

fn glance_syncs(
    projects: Vec<db::Project>,
    inventories: Vec<db::InventorySync>,
) -> GlanceSyncSummary {
    let projects = projects
        .into_iter()
        .filter(|item| item.last_sync_status == "failed")
        .map(|item| GlanceSync {
            id: item.id,
            name: item.name,
            kind: item.source_type,
            last_sync_at: item.last_sync_at,
        })
        .collect();
    let inventories = inventories
        .into_iter()
        .map(|item| GlanceSync {
            id: item.id,
            name: item.name,
            kind: item.source_kind,
            last_sync_at: item.last_sync_at,
        })
        .collect();
    GlanceSyncSummary {
        projects,
        inventories,
    }
}

fn glance_workflows(workflows: &GlanceWorkflowRuns) -> GlanceWorkflowSummary {
    GlanceWorkflowSummary {
        running: rows(workflows.running),
        failed: rows(workflows.failed),
        failed_window_hours: rows(WORKFLOW_FAILED_WINDOW_HOURS),
        items: workflows
            .items
            .iter()
            .map(|run| GlanceWorkflowRun {
                id: run.id.clone(),
                workflow_id: run.workflow_id.clone(),
                name: run.name.clone(),
                status: run.status.clone(),
                created_at: run.created_at.clone(),
                finished_at: run.finished_at.clone(),
            })
            .collect(),
    }
}

#[derive(Clone, Default)]
struct DashboardDay {
    started: u64,
    successful: u64,
    failed: u64,
    canceled: u64,
}

#[derive(Default)]
struct DashboardTemplate {
    runs: u64,
    failed: u64,
    duration_secs: u64,
    timed: u64,
}

fn local_bucket_start(timezone: &TimeZone, date: Date, hour: u32) -> Timestamp {
    let hour = i8::try_from(hour).unwrap_or(0);
    let time = Time::new(hour, 0, 0, 0).unwrap_or(Time::MIN);
    timezone
        .to_zoned_datetime(date.to_datetime(time))
        .map_or_else(|_| wall_utc(date, time), |local| local.timestamp())
}

fn wall_utc(date: Date, time: Time) -> Timestamp {
    TimeZone::UTC
        .to_zoned_datetime(date.to_datetime(time))
        .map_or(Timestamp::UNIX_EPOCH, |local| local.timestamp())
}

fn bucket_starts(first: Date, count: usize, hourly: bool, timezone: &TimeZone) -> Vec<Timestamp> {
    (0..count)
        .filter_map(|offset| {
            let date = if hourly {
                first
            } else {
                add_days(first, i64::try_from(offset).ok()?)?
            };
            let hour = if hourly {
                u32::try_from(offset).ok()?
            } else {
                0
            };
            Some(local_bucket_start(timezone, date, hour))
        })
        .collect()
}

fn add_days(date: Date, days: i64) -> Option<Date> {
    Span::new()
        .try_days(days)
        .ok()
        .and_then(|span| date.checked_add(span).ok())
}

fn average(total: u64, count: u64) -> u64 {
    if count == 0 {
        0
    } else {
        ((total as f64) / (count as f64)).round() as u64
    }
}

pub async fn dashboard(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Query(query): Query<DashboardQuery>,
) -> AppResult<Json<DashboardResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let days = query.days.trim().parse::<i64>().unwrap_or(1).clamp(1, 14);
    let zone_name = if query.tz.trim().is_empty() {
        query.timezone.trim()
    } else {
        query.tz.trim()
    };
    let timezone = crate::timezone::get(zone_name).unwrap_or(TimeZone::UTC);
    let now = Timestamp::now();
    let today = now.to_zoned_datetime(timezone.clone()).date();
    let first = add_days(today, -(days - 1)).unwrap_or(today);
    let hourly = days == 1;
    let bucket_count = if hourly { 24 } else { days as usize };
    let starts = bucket_starts(first, bucket_count, hourly, &timezone);
    let from = starts
        .first()
        .copied()
        .map_or_else(|| utc_stamp(now), utc_stamp);
    let to = utc_stamp(now);
    let stamps: Vec<String> = starts.iter().map(|stamp| utc_stamp(*stamp)).collect();
    let activity = state
        .store()
        .dashboard_activity(&team, &from, &to, &stamps)?;
    let cache = state.cache_probe.summary(&state.cfg.data_dir, &team).await;
    let (buckets, totals, by_template) = summarize_activity(activity, bucket_count);
    let series = dashboard_series(&buckets, first, today, hourly);
    Ok(Json(DashboardResponse {
        range_days: days,
        timezone: timezone.iana_name().unwrap_or("UTC").to_string(),
        from,
        to,
        series,
        totals,
        by_template,
        cache: DashboardCacheResponse {
            collections: cache.collections,
            roles: cache.roles,
            tofu_bytes: cache.tofu_bytes,
        },
    }))
}

fn bucket_mut(buckets: &mut [DashboardDay], bucket: i64) -> Option<&mut DashboardDay> {
    usize::try_from(bucket)
        .ok()
        .and_then(|index| buckets.get_mut(index))
}

fn apply_status(
    day: &mut DashboardDay,
    totals: &mut DashboardTotalsResponse,
    status: &str,
    runs: u64,
) {
    match status {
        "successful" => {
            day.successful += runs;
            totals.successful += runs;
        }
        "failed" => {
            day.failed += runs;
            totals.failed += runs;
        }
        "canceled" => {
            day.canceled += runs;
            totals.canceled += runs;
        }
        _ => {}
    }
}

fn summarize_activity(
    activity: DashboardActivity,
    bucket_count: usize,
) -> (
    Vec<DashboardDay>,
    DashboardTotalsResponse,
    Vec<DashboardTemplateResponse>,
) {
    let mut buckets = vec![DashboardDay::default(); bucket_count];
    let mut totals = DashboardTotalsResponse {
        started: 0,
        finished: 0,
        successful: 0,
        failed: 0,
        canceled: 0,
        mean_duration: 0,
    };
    let mut templates: HashMap<String, DashboardTemplate> = HashMap::new();
    let mut duration_sum = 0_u64;
    let mut duration_count = 0_u64;
    for item in activity.started {
        let Some(day) = bucket_mut(&mut buckets, item.bucket) else {
            continue;
        };
        let count = rows(item.jobs);
        day.started += count;
        totals.started += count;
    }
    for item in activity.finished {
        let Some(day) = bucket_mut(&mut buckets, item.bucket) else {
            continue;
        };
        let runs = rows(item.runs);
        apply_status(day, &mut totals, &item.status, runs);
        totals.finished += runs;
        duration_sum += rows(item.seconds);
        duration_count += rows(item.timed);
        if let Some(name) = item.template_name {
            let entry = templates.entry(name).or_default();
            entry.runs += runs;
            if item.status == "failed" {
                entry.failed += runs;
            }
            entry.duration_secs += rows(item.seconds);
            entry.timed += rows(item.timed);
        }
    }
    totals.mean_duration = average(duration_sum, duration_count);
    (buckets, totals, template_ranking(templates))
}

fn template_ranking(
    templates: HashMap<String, DashboardTemplate>,
) -> Vec<DashboardTemplateResponse> {
    let mut by_template: Vec<DashboardTemplateResponse> = templates
        .into_iter()
        .map(|(name, entry)| DashboardTemplateResponse {
            name,
            runs: entry.runs,
            failed: entry.failed,
            avg_duration: average(entry.duration_secs, entry.timed),
        })
        .collect();
    by_template.sort_by(|a, b| {
        b.failed
            .cmp(&a.failed)
            .then(b.runs.cmp(&a.runs))
            .then(a.name.cmp(&b.name))
    });
    by_template
}

fn dashboard_series(
    buckets: &[DashboardDay],
    first: Date,
    today: Date,
    hourly: bool,
) -> Vec<DashboardSeriesResponse> {
    buckets
        .iter()
        .enumerate()
        .map(|(offset, day)| DashboardSeriesResponse {
            date: if hourly {
                today.to_string()
            } else {
                add_days(first, i64::try_from(offset).unwrap_or(0))
                    .unwrap_or(today)
                    .to_string()
            },
            hour: hourly.then_some(offset as u32),
            started: day.started,
            successful: day.successful,
            failed: day.failed,
            canceled: day.canceled,
        })
        .collect()
}

pub async fn cache(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<Json<CacheResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let report = state.cache_probe.report(&state.cfg.data_dir, &team).await;
    Ok(Json(CacheResponse {
        collections_bytes: report.collections_bytes,
        roles_bytes: report.roles_bytes,
        tofu_bytes: report.tofu_bytes,
        collections: report.collections,
        roles: report.roles,
        note: "the_cache_holds_dependencies_and_keeps_the_opentofu_state",
    }))
}

/// Clears the disposable cache of one team. The route stays owner-only, and a
/// pending or running job of that team blocks it so a job never loses the
/// collections or providers it is using.
pub async fn clear_cache(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<StatusCode> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Owner)?;
    let team_name = state
        .store()
        .team_by_id(&team)?
        .map(|item| item.name)
        .unwrap_or_default();
    {
        let _cache = state
            .cache
            .lock()
            .map_err(|_| ApiError::Internal("cache lock is damaged".into()))?;
        if state.store().team_jobs_busy(&team)? {
            return Err(ApiError::conflict("a_job_is_running"));
        }
        cacheinfo::clear_team_cache(&state.cfg.data_dir, &team)
            .map_err(|err| ApiError::Internal(format!("clear the cache: {err}")))?;
    }
    state.cache_probe.invalidate(&team).await;
    activity::note(
        &state,
        &team,
        &user.username,
        "delete",
        "cache",
        &team,
        &team_name,
        "success",
    );
    Ok(StatusCode::NO_CONTENT)
}

pub async fn cache_entries(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<Json<CacheEntriesResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Owner)?;
    let details = state.cache_probe.details(&state.cfg.data_dir, &team).await;
    Ok(Json(CacheEntriesResponse {
        entries: details.entries,
        note: "the_cache_holds_dependencies_and_keeps_the_opentofu_state",
        refreshing: !details.ready,
    }))
}

fn encoded_separator(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.contains("%2f") || lower.contains("%5c")
}

pub async fn delete_cache_entry(
    State(state): State<Shared>,
    OriginalUri(uri): OriginalUri,
    Path(path): Path<String>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<StatusCode> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Owner)?;
    if encoded_separator(uri.path()) {
        return Err(ApiError::bad("invalid_cache_entry"));
    }
    {
        let _cache = state
            .cache
            .lock()
            .map_err(|_| ApiError::Internal("cache lock is damaged".into()))?;
        if state.store().team_jobs_busy(&team)? {
            return Err(ApiError::conflict("a_job_is_running"));
        }
        cacheinfo::remove_team_cache_item(&state.cfg.data_dir, &team, &path).map_err(|error| {
            match error {
                cacheinfo::RemoveCacheError::Invalid => ApiError::bad("invalid_cache_entry"),
                cacheinfo::RemoveCacheError::NotFound => ApiError::NotFound,
                cacheinfo::RemoveCacheError::Io(error) => {
                    ApiError::Internal(format!("remove the cache entry: {error}"))
                }
            }
        })?;
    }
    state.cache_probe.invalidate(&team).await;
    activity::note(
        &state,
        &team,
        &user.username,
        "delete",
        "cache",
        &team,
        &path,
        "success",
    );
    Ok(StatusCode::NO_CONTENT)
}

pub async fn plugins(user: AuthUser) -> Json<PluginListResponse> {
    let _ = user;
    Json(PluginListResponse(
        runner::tools()
            .iter()
            .map(|tool| PluginResponse {
                id: tool.id,
                summary: tool.summary,
            })
            .collect(),
    ))
}

fn admin_routes() -> Router<Shared> {
    Router::new()
        .route("/maintenance", get(maintenance_status))
        .route("/admin/backup", get(download).post(restore))
        .route("/admin/database/status", get(database_status))
        .route("/admin/database/check", post(database_check))
        .route("/admin/database/migrate", post(database_migrate))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES))
}

const MAX_UPLOAD_BYTES: usize = super::service::MAX_BYTES as usize;
const MAX_UPLOAD_LABEL: &str = "256 MiB";

fn upload_error(rejection: BytesRejection) -> ApiError {
    match rejection {
        BytesRejection::FailedToBufferBody(FailedToBufferBody::LengthLimitError(_)) => {
            ApiError::too_large_vars("the_backup_is_too_large", [("limit", MAX_UPLOAD_LABEL)])
        }
        _ => ApiError::Internal("the upload cannot be read".into()),
    }
}

#[derive(Deserialize, Default)]
pub struct DownloadQuery {
    #[serde(default)]
    tofu_state: bool,
}

#[derive(Serialize)]
pub(super) struct MaintenanceResponse {
    active: bool,
    since: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

impl MaintenanceResponse {
    fn new(since: Option<String>, reason: Option<&'static str>) -> Self {
        let active = since.is_some();
        Self {
            active,
            since,
            reason: if active { reason } else { None },
        }
    }
}

#[derive(Serialize)]
pub(super) struct RestoreResponse {
    restored: bool,
    engine: &'static str,
    previous: &'static str,
}

#[derive(Serialize)]
pub(super) struct DatabaseStatusResponse {
    engine: &'static str,
    supported: bool,
    maintenance: MaintenanceResponse,
    migration: MigrationStatus,
}

#[derive(Serialize)]
pub(super) struct DatabaseCheckResponse {
    all_passed: bool,
    id: Option<String>,
    checks: Vec<CheckResult>,
}

#[derive(Serialize)]
pub(super) struct DatabaseMigrateResponse {
    started: bool,
}

pub async fn download(
    State(state): State<Shared>,
    Query(query): Query<DownloadQuery>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<Response> {
    if !user.is_admin {
        return Err(ApiError::Forbidden);
    }
    auth::reject_read_only_token(&state, &headers)?;
    let bytes = super::service::export(&state, query.tofu_state)?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zip"),
            ),
            (
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=\"koreograf-backup.zip\""),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        bytes,
    )
        .into_response())
}

pub async fn restore(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    body: Result<Bytes, BytesRejection>,
) -> AppResult<Response> {
    if !user.is_admin {
        return Err(ApiError::Forbidden);
    }
    if headers
        .get("x-restore-confirm")
        .and_then(|value| value.to_str().ok())
        != Some("ERSETZEN")
    {
        return Err(ApiError::bad("confirm_the_replacement_with_ersetzen"));
    }
    let body = body.map_err(upload_error)?;
    super::service::restore(&state, &body)?;
    let mut response = (
        StatusCode::OK,
        Json(RestoreResponse {
            restored: true,
            engine: state.engine(),
            previous: "restore-previous.zip",
        }),
    )
        .into_response();
    let cookie = HeaderValue::from_str(&auth::clear_cookie(auth::request_cookie_secure(
        &state.cfg, &headers,
    )))
    .map_err(|err| ApiError::Internal(err.to_string()))?;
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DatabaseTargetBody {
    host: String,
    #[serde(default = "default_port")]
    port: u16,
    database: String,
    user: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    sslmode: String,
    ca_file: Option<String>,
}

fn default_port() -> u16 {
    5432
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DatabaseStartBody {
    id: String,
}

fn admin(user: &AuthUser) -> AppResult<()> {
    if user.is_admin {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn work_blocks_migration(state: &Shared) -> AppResult<bool> {
    if state.store().busy()? || !state.job_queue.is_empty() {
        return Ok(true);
    }
    let procs = state
        .procs
        .lock()
        .map_err(|_| ApiError::Internal("job state is damaged".into()))?;
    Ok(!procs.is_empty())
}

fn migration_lock(state: &Shared) -> AppResult<std::sync::MutexGuard<'_, Runtime>> {
    state
        .migration
        .lock()
        .map_err(|_| ApiError::Internal("migration state is damaged".into()))
}

pub async fn maintenance_status(State(state): State<Shared>) -> Json<MaintenanceResponse> {
    Json(MaintenanceResponse::new(
        state.maintenance_since(),
        state.maintenance_reason(),
    ))
}

pub async fn database_status(
    State(state): State<Shared>,
    user: AuthUser,
) -> AppResult<Json<DatabaseStatusResponse>> {
    admin(&user)?;
    let runtime = migration_lock(&state)?;
    Ok(Json(DatabaseStatusResponse {
        engine: state.engine(),
        supported: state.engine() == "sqlite",
        maintenance: MaintenanceResponse::new(
            runtime.maintenance_since.clone(),
            runtime.maintenance_reason,
        ),
        migration: runtime.status.clone(),
    }))
}

pub async fn database_check(
    State(state): State<Shared>,
    user: AuthUser,
    ApiJson(body): ApiJson<DatabaseTargetBody>,
) -> AppResult<Json<DatabaseCheckResponse>> {
    admin(&user)?;
    if state.engine() != "sqlite" {
        return Err(ApiError::bad("database_already_on_postgresql"));
    }
    let target = super::service::parse_form_target(
        &body.host,
        body.port,
        &body.database,
        &body.user,
        &body.password,
        &body.sslmode,
        body.ca_file.as_deref(),
    )?;
    {
        let mut runtime = migration_lock(&state)?;
        if runtime.status.running || runtime.maintenance_since.is_some() {
            return Err(ApiError::conflict_vars(
                "database_migration_already_running",
                [("field", "id")],
            ));
        }
        runtime.pending = None;
    }
    let source = state.cfg.data_dir.join("koreograf.db");
    let checks = super::service::run_checks(&target, &source).await;
    let passed = super::service::all_passed(&checks);
    let id = if passed {
        let id = Uuid::new_v4().to_string();
        let mut runtime = migration_lock(&state)?;
        runtime.pending = Some(PendingTarget {
            id: id.clone(),
            config: target,
        });
        Some(id)
    } else {
        None
    };
    Ok(Json(DatabaseCheckResponse {
        all_passed: passed,
        id,
        checks,
    }))
}

pub async fn database_migrate(
    State(state): State<Shared>,
    user: AuthUser,
    ApiJson(body): ApiJson<DatabaseStartBody>,
) -> AppResult<(StatusCode, Json<DatabaseMigrateResponse>)> {
    admin(&user)?;
    if state.engine() != "sqlite" {
        return Err(ApiError::bad("database_already_on_postgresql"));
    }
    let target = start_migration(&state, &user, &body.id)?;
    tracing::info!(
        audit = %super::service::audit_line(&super::service::audit_entry(&user.username, &target)),
        "database migration started"
    );
    let task_state = state.clone();
    let username = user.username.clone();
    tokio::spawn(async move {
        run_migration(task_state, target, username).await;
    });
    Ok((
        StatusCode::ACCEPTED,
        Json(DatabaseMigrateResponse { started: true }),
    ))
}

pub(crate) fn start_migration(
    state: &Shared,
    user: &AuthUser,
    id: &str,
) -> AppResult<crate::PostgresConfig> {
    let mut runtime = migration_lock(state)?;
    if runtime.status.running || runtime.maintenance_since.is_some() {
        return Err(ApiError::conflict_vars(
            "database_migration_already_running",
            [("field", "id")],
        ));
    }
    let Some(pending) = runtime.pending.as_ref() else {
        return Err(ApiError::bad("run_the_checks_again"));
    };
    if pending.id != id {
        return Err(ApiError::bad("run_the_checks_again"));
    }
    if work_blocks_migration(state)? {
        return Err(ApiError::conflict_vars(
            "finish_or_cancel_running_jobs",
            [("field", "id")],
        ));
    }
    #[cfg(test)]
    hold_busy_window(&mut runtime);
    let target = match runtime.pending.take() {
        Some(pending) => pending.config,
        None => return Err(ApiError::bad("run_the_checks_again")),
    };
    let started_at = db::now();
    let audit = super::service::audit_entry(&user.username, &target);
    runtime.status = MigrationStatus {
        running: true,
        started_at: Some(started_at.clone()),
        target_host: target.target(),
        url: super::service::target_url(&target),
        tables: MigrationStatus::empty_tables(),
        audit: Some(audit.clone()),
        ..MigrationStatus::default()
    };
    runtime.maintenance_since = Some(started_at);
    runtime.maintenance_reason = Some("migration");
    Ok(target)
}

#[cfg(test)]
fn hold_busy_window(runtime: &mut Runtime) {
    let Some(window) = runtime.busy_window.take() else {
        return;
    };
    let _ = window.entered.send(());
    let _ = window.resume.recv();
}

async fn run_migration(state: Shared, target: crate::PostgresConfig, user: String) {
    let snapshot = state
        .cfg
        .data_dir
        .join(format!("migration-{}.db", Uuid::new_v4()));
    let result = copy_database(&state, &target, &snapshot).await;
    remove_snapshot(&snapshot);
    let host = target.target();
    match result {
        Ok(rows) => finish_migration(&state, &user, &host, rows),
        Err(_) => fail_migration(&state, &user, &host),
    }
}

async fn copy_database(
    state: &Shared,
    target: &crate::PostgresConfig,
    snapshot: &std::path::Path,
) -> AppResult<i64> {
    state.store().export_sqlite(snapshot)?;
    super::service::check_source(snapshot)
        .map_err(|_| ApiError::bad("database_migration_failed"))?;
    let client = crate::backend::connect_client(target)
        .await
        .map_err(|_| ApiError::bad("database_migration_failed"))?;
    super::service::precheck(&client)
        .await
        .map_err(|_| ApiError::bad("database_migration_failed"))?;
    let progress_state = state.clone();
    super::service::copy_source(&client, snapshot, move |table, rows| {
        if let Ok(mut runtime) = progress_state.migration.lock() {
            if let Some(item) = runtime
                .status
                .tables
                .iter_mut()
                .find(|item| item.table == table)
            {
                item.rows = rows;
                item.done = true;
            }
            runtime.status.rows += rows;
        }
    })
    .await
    .map_err(|_| ApiError::bad("database_migration_failed"))
}

fn finish_migration(state: &Shared, user: &str, host: &str, rows: i64) {
    if let Ok(mut runtime) = state.migration.lock() {
        runtime.status.running = false;
        runtime.status.done = true;
        runtime.status.failed = false;
        runtime.status.rows = rows;
        runtime.status.finished_at = Some(db::now());
        runtime.status.error = None;
    }
    tracing::info!(
        user = %user,
        target = %host,
        rows,
        "database migration finished; restart with the new database URL"
    );
}

fn fail_migration(state: &Shared, user: &str, host: &str) {
    if let Ok(mut runtime) = state.migration.lock() {
        runtime.status.running = false;
        runtime.status.done = false;
        runtime.status.failed = true;
        runtime.status.finished_at = Some(db::now());
        runtime.status.error = Some("database_migration_failed");
        runtime.maintenance_since = None;
        runtime.maintenance_reason = None;
    }
    tracing::error!(
        user = %user,
        target = %host,
        "database migration failed; Koreograf stays on SQLite"
    );
}

fn remove_snapshot(snapshot: &std::path::Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut name = snapshot.as_os_str().to_os_string();
        name.push(suffix);
        let _ = std::fs::remove_file(std::path::PathBuf::from(name));
    }
}
