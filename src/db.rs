use std::fs;
use std::path::Path;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

use crate::error::{ApiError, AppResult};

pub(crate) const SCHEMA_VERSION: u32 = 27;
const BASELINE_VERSION: u32 = 1;

/// Stored timestamps keep the UTC RFC 3339 shape with second precision.
const STORED_FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";

/// A session row moves its last-seen time at most once per interval, so a
/// request does not force a write on every call.
pub(crate) const SESSION_TOUCH_SECS: i64 = 60;
pub(crate) const SESSION_LIFETIME_SECS: i64 = 7 * 24 * 3600;

pub fn now() -> String {
    stored(jiff::Timestamp::now())
}

fn stored(at: jiff::Timestamp) -> String {
    at.strftime(STORED_FORMAT).to_string()
}

pub fn plus_secs(secs: i64) -> String {
    jiff::Timestamp::now()
        .checked_add(jiff::SignedDuration::from_secs(secs))
        .map_or_else(|_| now(), stored)
}

/// Timestamp `days` days in the past, in the stored UTC format.
pub fn minus_days(days: u64) -> Option<String> {
    let days = i64::try_from(days).ok()?;
    let secs = days.checked_mul(86_400)?;
    let cutoff = jiff::Timestamp::now()
        .checked_sub(jiff::SignedDuration::from_secs(secs))
        .ok()?;
    Some(stored(cutoff))
}

pub fn has_expired(expires_at: Option<&str>) -> bool {
    expires_at.is_some_and(|value| value <= now().as_str())
}

pub(crate) struct Migration {
    pub(crate) version: u32,
    pub(crate) name: &'static str,
    pub(crate) sql: &'static str,
}

pub(crate) const SQLITE_MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "0001_baseline",
        sql: include_str!("../migrations/sqlite/0001_baseline.sql"),
    },
    Migration {
        version: 2,
        name: "0002_workflow_version",
        sql: include_str!("../migrations/sqlite/0002_workflow_version.sql"),
    },
    Migration {
        version: 3,
        name: "0003_host_results",
        sql: include_str!("../migrations/sqlite/0003_host_results.sql"),
    },
    Migration {
        version: 4,
        name: "0004_sync_actor",
        sql: include_str!("../migrations/sqlite/0004_sync_actor.sql"),
    },
    Migration {
        version: 5,
        name: "0005_activity",
        sql: include_str!("../migrations/sqlite/0005_activity.sql"),
    },
    Migration {
        version: 6,
        name: "0006_api_token_expiry",
        sql: include_str!("../migrations/sqlite/0006_api_token_expiry.sql"),
    },
    Migration {
        version: 7,
        name: "0007_session_identity",
        sql: include_str!("../migrations/sqlite/0007_session_identity.sql"),
    },
    Migration {
        version: 8,
        name: "0008_api_token_scope",
        sql: include_str!("../migrations/sqlite/0008_api_token_scope.sql"),
    },
    Migration {
        version: 9,
        name: "0009_hook_delivery_indexes",
        sql: include_str!("../migrations/sqlite/0009_hook_delivery_indexes.sql"),
    },
    Migration {
        version: 10,
        name: "0010_inventory_vars",
        sql: include_str!("../migrations/sqlite/0010_inventory_vars.sql"),
    },
    Migration {
        version: 11,
        name: "0011_service_accounts",
        sql: include_str!("../migrations/sqlite/0011_service_accounts.sql"),
    },
    Migration {
        version: 12,
        name: "0012_prompt_fields",
        sql: include_str!("../migrations/sqlite/0012_prompt_fields.sql"),
    },
    Migration {
        version: 13,
        name: "0013_template_groups",
        sql: include_str!("../migrations/sqlite/0013_template_groups.sql"),
    },
    Migration {
        version: 14,
        name: "0014_template_single_group",
        sql: include_str!("../migrations/sqlite/0014_template_single_group.sql"),
    },
    Migration {
        version: 15,
        name: "0015_host_latest",
        sql: include_str!("../migrations/sqlite/0015_host_latest.sql"),
    },
    Migration {
        version: 16,
        name: "0016_overview_job_window",
        sql: include_str!("../migrations/sqlite/0016_overview_job_window.sql"),
    },
    Migration {
        version: 17,
        name: "0017_job_finish_indexes",
        sql: include_str!("../migrations/sqlite/0017_job_finish_indexes.sql"),
    },
    Migration {
        version: 18,
        name: "0018_state_invariants",
        sql: include_str!("../migrations/sqlite/0018_state_invariants.sql"),
    },
    Migration {
        version: 19,
        name: "0019_template_fact_cache",
        sql: include_str!("../migrations/sqlite/0019_template_fact_cache.sql"),
    },
    Migration {
        version: 20,
        name: "0020_session_client",
        sql: include_str!("../migrations/sqlite/0020_session_client.sql"),
    },
    Migration {
        version: 21,
        name: "0021_constructed_inventories",
        sql: include_str!("../migrations/sqlite/0021_constructed_inventories.sql"),
    },
    Migration {
        version: 22,
        name: "0022_hashed_session_tokens",
        sql: include_str!("../migrations/sqlite/0022_hashed_session_tokens.sql"),
    },
    Migration {
        version: 23,
        name: "0023_activity_team_created_id",
        sql: include_str!("../migrations/sqlite/0023_activity_team_created_id.sql"),
    },
    Migration {
        version: 24,
        name: "0024_job_list_indexes",
        sql: include_str!("../migrations/sqlite/0024_job_list_indexes.sql"),
    },
    Migration {
        version: 25,
        name: "0025_mail_notifications",
        sql: include_str!("../migrations/sqlite/0025_mail_notifications.sql"),
    },
    Migration {
        version: 26,
        name: "0026_workflow_run_graph",
        sql: include_str!("../migrations/sqlite/0026_workflow_run_graph.sql"),
    },
    Migration {
        version: 27,
        name: "0027_schedule_fire_claim",
        sql: include_str!("../migrations/sqlite/0027_schedule_fire_claim.sql"),
    },
];

pub(crate) const POSTGRES_MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "0001_baseline",
        sql: include_str!("../migrations/postgres/0001_baseline.sql"),
    },
    Migration {
        version: 2,
        name: "0002_workflow_version",
        sql: include_str!("../migrations/postgres/0002_workflow_version.sql"),
    },
    Migration {
        version: 3,
        name: "0003_host_results",
        sql: include_str!("../migrations/postgres/0003_host_results.sql"),
    },
    Migration {
        version: 4,
        name: "0004_sync_actor",
        sql: include_str!("../migrations/postgres/0004_sync_actor.sql"),
    },
    Migration {
        version: 5,
        name: "0005_activity",
        sql: include_str!("../migrations/postgres/0005_activity.sql"),
    },
    Migration {
        version: 6,
        name: "0006_api_token_expiry",
        sql: include_str!("../migrations/postgres/0006_api_token_expiry.sql"),
    },
    Migration {
        version: 7,
        name: "0007_session_identity",
        sql: include_str!("../migrations/postgres/0007_session_identity.sql"),
    },
    Migration {
        version: 8,
        name: "0008_api_token_scope",
        sql: include_str!("../migrations/postgres/0008_api_token_scope.sql"),
    },
    Migration {
        version: 9,
        name: "0009_hook_delivery_indexes",
        sql: include_str!("../migrations/postgres/0009_hook_delivery_indexes.sql"),
    },
    Migration {
        version: 10,
        name: "0010_inventory_vars",
        sql: include_str!("../migrations/postgres/0010_inventory_vars.sql"),
    },
    Migration {
        version: 11,
        name: "0011_service_accounts",
        sql: include_str!("../migrations/postgres/0011_service_accounts.sql"),
    },
    Migration {
        version: 12,
        name: "0012_prompt_fields",
        sql: include_str!("../migrations/postgres/0012_prompt_fields.sql"),
    },
    Migration {
        version: 13,
        name: "0013_template_groups",
        sql: include_str!("../migrations/postgres/0013_template_groups.sql"),
    },
    Migration {
        version: 14,
        name: "0014_template_single_group",
        sql: include_str!("../migrations/postgres/0014_template_single_group.sql"),
    },
    Migration {
        version: 15,
        name: "0015_host_latest",
        sql: include_str!("../migrations/postgres/0015_host_latest.sql"),
    },
    Migration {
        version: 16,
        name: "0016_overview_job_window",
        sql: include_str!("../migrations/postgres/0016_overview_job_window.sql"),
    },
    Migration {
        version: 17,
        name: "0017_job_finish_indexes",
        sql: include_str!("../migrations/postgres/0017_job_finish_indexes.sql"),
    },
    Migration {
        version: 18,
        name: "0018_state_invariants",
        sql: include_str!("../migrations/postgres/0018_state_invariants.sql"),
    },
    Migration {
        version: 19,
        name: "0019_template_fact_cache",
        sql: include_str!("../migrations/postgres/0019_template_fact_cache.sql"),
    },
    Migration {
        version: 20,
        name: "0020_session_client",
        sql: include_str!("../migrations/postgres/0020_session_client.sql"),
    },
    Migration {
        version: 21,
        name: "0021_constructed_inventories",
        sql: include_str!("../migrations/postgres/0021_constructed_inventories.sql"),
    },
    Migration {
        version: 22,
        name: "0022_hashed_session_tokens",
        sql: include_str!("../migrations/postgres/0022_hashed_session_tokens.sql"),
    },
    Migration {
        version: 23,
        name: "0023_activity_team_created_id",
        sql: include_str!("../migrations/postgres/0023_activity_team_created_id.sql"),
    },
    Migration {
        version: 24,
        name: "0024_job_list_indexes",
        sql: include_str!("../migrations/postgres/0024_job_list_indexes.sql"),
    },
    Migration {
        version: 25,
        name: "0025_mail_notifications",
        sql: include_str!("../migrations/postgres/0025_mail_notifications.sql"),
    },
    Migration {
        version: 26,
        name: "0026_workflow_run_graph",
        sql: include_str!("../migrations/postgres/0026_workflow_run_graph.sql"),
    },
    Migration {
        version: 27,
        name: "0027_schedule_fire_claim",
        sql: include_str!("../migrations/postgres/0027_schedule_fire_claim.sql"),
    },
];

const META_TABLE: &str = "CREATE TABLE IF NOT EXISTS schema_meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
)";

pub(crate) fn schema_version(c: &Connection) -> AppResult<u32> {
    Ok(c.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

fn check_supported(found: u32) -> AppResult<()> {
    if found > SCHEMA_VERSION {
        return Err(ApiError::Internal(format!(
            "The database uses schema {found}, but this build supports {SCHEMA_VERSION}. Upgrade Koreograf before opening it."
        )));
    }
    Ok(())
}

fn baseline_recorded(c: &Connection) -> AppResult<bool> {
    let has_meta: i64 = c.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM sqlite_master
            WHERE type = 'table' AND name = 'schema_meta'
         )",
        [],
        |row| row.get(0),
    )?;
    if has_meta == 0 {
        return Ok(false);
    }
    let value = c
        .query_row(
            "SELECT value FROM schema_meta WHERE key = 'migration:1'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(value.as_deref() == Some("0001_baseline"))
}

fn legacy_database_error() -> ApiError {
    ApiError::Internal(
        "The database predates the numbered baseline migration. Start Koreograf once on a release between 0.1.0-alpha.13 and this one to upgrade it, then start this build again."
            .to_string(),
    )
}

fn apply_sqlite_migrations(c: &Connection, migrations: &[Migration]) -> AppResult<()> {
    let mut found = schema_version(c)?;
    for migration in migrations {
        if migration.version <= found {
            continue;
        }
        let transaction = c.unchecked_transaction()?;
        transaction.execute_batch(migration.sql)?;
        transaction.pragma_update(None, "user_version", migration.version)?;
        transaction.execute(
            "INSERT INTO schema_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![format!("migration:{}", migration.version), migration.name],
        )?;
        transaction.commit()?;
        found = migration.version;
    }
    Ok(())
}

pub(crate) fn ensure_schema(c: &Connection) -> AppResult<()> {
    let found = schema_version(c)?;
    check_supported(found)?;
    let had_tables: i64 = c.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM sqlite_master
            WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
         )",
        [],
        |row| row.get(0),
    )?;
    if found <= BASELINE_VERSION && !baseline_recorded(c)? && (found > 0 || had_tables == 1) {
        return Err(legacy_database_error());
    }
    c.execute_batch(META_TABLE)?;
    apply_sqlite_migrations(c, SQLITE_MIGRATIONS)
}

pub(crate) async fn ensure_postgres_schema(client: &tokio_postgres::Client) -> AppResult<()> {
    client.batch_execute(META_TABLE).await?;
    let found: Option<String> = client
        .query_opt(
            "SELECT value FROM schema_meta WHERE key = 'schema_version'",
            &[],
        )
        .await?
        .map(|row| row.get(0));
    let found = found
        .as_deref()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    check_supported(found)?;
    apply_postgres_migrations(client, POSTGRES_MIGRATIONS, found).await?;
    Ok(())
}

pub(crate) async fn apply_postgres_migrations(
    client: &tokio_postgres::Client,
    migrations: &[Migration],
    mut found: u32,
) -> AppResult<()> {
    for migration in migrations {
        if migration.version <= found {
            continue;
        }
        client.batch_execute("BEGIN").await?;
        let result = async {
            client.batch_execute(migration.sql).await?;
            client
                .execute(
                    "INSERT INTO schema_meta (key, value) VALUES ('schema_version', $1)
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    &[&migration.version.to_string()],
                )
                .await?;
            client
                .execute(
                    "INSERT INTO schema_meta (key, value) VALUES ($1, $2)
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    &[&format!("migration:{}", migration.version), &migration.name],
                )
                .await?;
            Ok::<(), ApiError>(())
        }
        .await;
        match result {
            Ok(()) => {
                client.batch_execute("COMMIT").await?;
                found = migration.version;
            }
            Err(err) => {
                let _ = client.batch_execute("ROLLBACK").await;
                return Err(err);
            }
        }
    }
    Ok(())
}

pub fn open(path: &Path) -> AppResult<Connection> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    let conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let found = schema_version(&conn)?;
    check_supported(found)?;
    configure(&conn)?;
    ensure_schema(&conn)?;
    Ok(conn)
}

pub(crate) fn open_reader(path: &Path) -> AppResult<Connection> {
    let conn = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    configure(&conn)?;
    conn.pragma_update(None, "query_only", "ON")?;
    Ok(conn)
}

fn configure(conn: &Connection) -> AppResult<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct User {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub password_hash: Option<String>,
    pub auth_source: String,
    pub is_admin: bool,
    pub disabled: bool,
    pub email: Option<String>,
    pub created_at: String,
}

/// A user with `auth_source = "service"`. It never has a password, a session,
/// or the administrator flag; its team roles come from manual memberships.
#[derive(Clone, Debug)]
pub struct ServiceAccount {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub disabled: bool,
    pub created_at: String,
    pub created_by: Option<String>,
    pub created_by_username: Option<String>,
    pub team_count: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ApiToken {
    pub id: String,
    pub name: String,
    pub prefix: String,
    pub scope: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
    pub expires_at: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ApiTokenTimes {
    pub created_at: String,
    pub expires_at: Option<String>,
    pub scope: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Session {
    pub id: String,
    pub created_at: String,
    pub last_seen_at: Option<String>,
    pub expires_at: String,
    pub user_agent: Option<String>,
    pub source: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SessionTimes {
    pub id: String,
    pub created_at: String,
    pub last_seen_at: String,
    pub expires_at: String,
}

pub(crate) fn session_times() -> SessionTimes {
    let created_at = now();
    SessionTimes {
        id: uuid::Uuid::new_v4().to_string(),
        created_at: created_at.clone(),
        last_seen_at: created_at,
        expires_at: plus_secs(SESSION_LIFETIME_SECS),
    }
}

/// True when a request through a session should write `last_seen_at`. A
/// missing or malformed value is refreshed; a future value waits for the
/// clock to catch up instead of writing on every request.
pub(crate) fn session_touch_due(last_seen_at: Option<&str>, now: &str) -> bool {
    let Some(last_seen_at) = last_seen_at else {
        return true;
    };
    let (Ok(last), Ok(now)) = (
        last_seen_at.parse::<jiff::Timestamp>(),
        now.parse::<jiff::Timestamp>(),
    ) else {
        return true;
    };
    now.duration_since(last).as_secs() >= SESSION_TOUCH_SECS
}

pub(crate) fn token_touch_due(last_used_at: Option<&str>, now: &str) -> bool {
    session_touch_due(last_used_at, now)
}

#[derive(Clone, Debug, Serialize)]
pub struct UserMembership {
    pub team_id: String,
    pub team_name: String,
    pub organization_id: String,
    pub organization_name: String,
    pub role: String,
    pub source: String,
}

#[derive(Clone, Debug)]
pub struct Team {
    pub id: String,
    pub name: String,
    pub description: String,
    pub ldap_group: Option<String>,
    pub organization_id: String,
    pub organization_name: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Member {
    pub user_id: String,
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub source: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Project {
    pub id: String,
    pub team_id: String,
    pub organization_id: String,
    pub organization_name: String,
    pub name: String,
    pub source_type: String,
    #[serde(serialize_with = "serialize_source")]
    pub source: String,
    pub revision: String,
    pub credential_id: Option<String>,
    pub created_at: String,
    pub team_ids: Vec<String>,
    pub last_sync_at: String,
    pub last_sync_commit: String,
    pub last_sync_status: String,
    pub last_sync_by: String,
    /// True when an administrator last saved this project.
    #[serde(skip)]
    pub admin_saved: bool,
}

fn serialize_source<S>(source: &str, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(&crate::runner::mask_git_url(source))
}

#[derive(Clone, Debug, Serialize)]
pub struct Inventory {
    pub id: String,
    pub team_id: String,
    pub name: String,
    pub body: String,
    pub created_at: String,
    pub source_kind: String,
    pub source_json: String,
    pub credential_id: Option<String>,
    pub last_sync_at: String,
    pub last_sync_status: String,
    pub last_sync_by: String,
    /// Inventory-adjacent `group_vars` and `host_vars` files as a JSON array.
    pub vars_json: String,
    /// True when an administrator last saved this inventory.
    #[serde(skip)]
    pub admin_saved: bool,
}

#[derive(Clone, Debug)]
pub struct InventorySync {
    pub id: String,
    pub name: String,
    pub source_kind: String,
    pub last_sync_at: String,
}

#[derive(Clone, Debug)]
pub struct InventorySource {
    pub id: String,
    pub inventory_id: String,
    pub name: String,
    pub kind: String,
    pub source_json: String,
    pub credential_id: Option<String>,
    pub body: String,
    pub position: i64,
    pub created_at: String,
    /// Inventory-adjacent `group_vars` and `host_vars` files as a JSON array.
    pub vars_json: String,
}

#[derive(Clone, Debug)]
pub struct Credential {
    pub id: String,
    pub team_id: String,
    pub name: String,
    pub kind: String,
    pub secret_blob: String,
    pub created_at: String,
    pub auto: bool,
    pub disabled: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Environment {
    pub id: String,
    pub team_id: Option<String>,
    pub organization_id: Option<String>,
    pub name: String,
    pub tool: String,
    pub image: String,
    pub pull_policy: String,
    pub network: String,
    pub description: String,
    pub created_at: String,
    pub scope: String,
    pub organization_name: String,
    pub team_name: String,
}

#[derive(Clone, Debug)]
pub struct Template {
    pub id: String,
    pub team_id: String,
    pub name: String,
    pub description: String,
    pub tool: String,
    pub project_id: Option<String>,
    pub inventory_id: Option<String>,
    pub credential_id: Option<String>,
    pub environment_id: Option<String>,
    /// True when the template explicitly runs on the controller.
    pub no_environment: bool,
    pub entrypoint: String,
    pub extra_vars: String,
    pub spec: String,
    pub created_at: String,
    pub update_on_launch: bool,
    /// True when an administrator last saved this template.
    pub admin_saved: bool,
    /// When set, the launch dialog may replace inventory, credentials, and Ansible options.
    pub prompt_on_launch: bool,
    /// JSON list of the fields the launch dialog may replace for this template.
    pub prompt_fields: String,
    pub group_id: Option<String>,
    /// True when Ansible keeps facts in the team and inventory cache.
    pub fact_cache: bool,
    pub notify_recipients: String,
    pub notify_events: String,
}

#[derive(Clone, Debug)]
pub struct TemplateGroup {
    pub id: String,
    pub team_id: String,
    pub name: String,
    pub position: i64,
}

#[derive(Clone, Debug)]
pub struct TemplateGroupDraft {
    pub id: Option<String>,
    pub name: String,
}

/// Every promptable field, in the order the template form and API responses
/// use. Forks, diff, the project, the entry path, and the execution
/// environment stay unprompted.
pub const PROMPT_FIELDS: &[&str] = &[
    "inventory",
    "credentials",
    "extra_vars",
    "limit",
    "tags",
    "skip_tags",
    "job_type",
    "verbosity",
    "action",
];

pub fn prompt_field_fits_tool(tool: &str, field: &str) -> bool {
    match field {
        "credentials" | "extra_vars" => matches!(tool, "ansible" | "opentofu" | "shell"),
        "inventory" | "limit" | "tags" | "skip_tags" | "job_type" | "verbosity" => {
            tool == "ansible"
        }
        "action" => tool == "opentofu",
        _ => false,
    }
}

/// Drops keys that do not fit the tool, removes duplicates, and returns the
/// canonical order. A caller that accepts stored fields rejects unknown names
/// before this point.
pub fn normalize_prompt_fields(tool: &str, fields: &[String]) -> Vec<String> {
    PROMPT_FIELDS
        .iter()
        .filter(|field| {
            let field = **field;
            prompt_field_fits_tool(tool, field) && fields.iter().any(|item| item == field)
        })
        .map(|field| (**field).to_string())
        .collect()
}

impl Template {
    pub fn prompt_fields(&self) -> Vec<String> {
        json_list(&self.prompt_fields)
    }

    /// True when the template's own list asks for `field`, or the master flag
    /// covers every field while that list is empty.
    pub fn prompts_field(&self, field: &str) -> bool {
        let fields = self.prompt_fields();
        if fields.is_empty() {
            return self.prompt_on_launch;
        }
        prompt_field_fits_tool(&self.tool, field) && fields.iter().any(|item| item == field)
    }
}

#[derive(Clone, Debug)]
pub struct JobQuery {
    pub limit: i64,
    pub offset: i64,
    pub q: String,
    pub status: String,
    pub tool: String,
    pub trigger: String,
    pub template_id: String,
    pub since: String,
    pub until: String,
}

impl Default for JobQuery {
    fn default() -> Self {
        Self {
            limit: 25,
            offset: 0,
            q: String::new(),
            status: String::new(),
            tool: String::new(),
            trigger: String::new(),
            template_id: String::new(),
            since: String::new(),
            until: String::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: String,
    pub team_id: String,
    pub template_id: Option<String>,
    pub workflow_job_id: Option<String>,
    pub workflow_node_id: Option<String>,
    pub name: String,
    pub tool: String,
    pub status: String,
    pub extra_vars: String,
    pub launched_by: String,
    pub trigger: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: String,
    /// Resolved launch parameters. Empty for jobs created before this column.
    pub parameters: String,
    /// JSON `{"hosts":[...],"recap":bool}` or a bare host array.
    pub failed_hosts: String,
}

#[derive(Clone, Debug)]
pub struct JobEvent {
    pub id: i64,
    pub ts: String,
    pub stream: String,
    pub line: String,
}

#[derive(Clone, Debug)]
pub struct HostRun {
    pub host: String,
    pub playbook: String,
    pub role: String,
    pub result: String,
    pub ok: u64,
    pub changed: u64,
    pub failed: u64,
    pub unreachable: u64,
    pub skipped: u64,
}

impl HostRun {
    pub fn success(&self) -> bool {
        self.failed == 0 && self.unreachable == 0
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct HostHistoryEntry {
    pub id: i64,
    pub job_id: String,
    pub job_name: String,
    pub job_status: String,
    pub host: String,
    pub playbook: String,
    pub role: String,
    pub result: String,
    pub ok: i64,
    pub changed: i64,
    pub failed: i64,
    pub unreachable: i64,
    pub skipped: i64,
    pub time: String,
}

#[derive(Clone, Debug)]
pub struct Workflow {
    pub id: String,
    pub team_id: String,
    pub name: String,
    pub description: String,
    pub graph: String,
    pub created_at: String,
    /// True when an administrator last saved this workflow.
    pub admin_saved: bool,
    pub version: i64,
    pub notify_recipients: String,
    pub notify_events: String,
}

#[derive(Clone, Debug)]
pub struct WorkflowJob {
    pub id: String,
    pub workflow_id: Option<String>,
    pub team_id: String,
    pub name: String,
    pub status: String,
    pub extra_vars: String,
    pub launched_by: String,
    pub trigger: String,
    pub created_at: String,
    pub finished_at: Option<String>,
    /// Graph stored at launch. `'{}'` marks a run from before the snapshot.
    pub graph: String,
}

#[derive(Clone, Debug)]
pub struct WorkflowNodeRow {
    pub node_id: String,
    pub phase: String,
    pub job_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Hook {
    pub id: String,
    pub team_id: String,
    pub name: String,
    pub token: String,
    pub match_alertname: String,
    pub match_status: String,
    pub template_id: Option<String>,
    pub workflow_id: Option<String>,
    pub extra_vars: String,
    pub enabled: bool,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Delivery {
    pub id: String,
    pub hook_id: String,
    pub hook_name: String,
    pub status: String,
    pub summary: String,
    pub job_id: Option<String>,
    pub workflow_job_id: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct MailDelivery {
    pub id: String,
    pub team_id: String,
    pub kind: String,
    pub target_id: String,
    pub template_name: String,
    pub recipients: Vec<String>,
    pub status: String,
    pub error: String,
    pub created_at: String,
}

pub struct NewMailDelivery<'a> {
    pub id: &'a str,
    pub team_id: &'a str,
    pub kind: &'a str,
    pub target_id: &'a str,
    pub template_name: &'a str,
    pub recipients: &'a str,
    pub status: &'a str,
    pub error: &'a str,
}

#[derive(Clone, Debug, Serialize)]
pub struct Organization {
    pub id: String,
    pub name: String,
    pub description: String,
    pub created_at: String,
}

pub struct CredentialUsage {
    pub inventory_id: Option<String>,
    pub inventory_name: Option<String>,
    pub source_id: Option<String>,
    pub source_name: Option<String>,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub template_id: Option<String>,
    pub template_name: Option<String>,
}

pub fn environment_visible(item: &Environment, team: &Team) -> bool {
    if let Some(owner) = item.team_id.as_deref().filter(|id| !id.is_empty()) {
        return owner == team.id;
    }
    if let Some(organization_id) = item.organization_id.as_deref().filter(|id| !id.is_empty()) {
        return !team.organization_id.is_empty() && organization_id == team.organization_id;
    }
    true
}

#[derive(Clone, Copy, Debug)]
pub struct NewDelivery<'a> {
    pub id: &'a str,
    pub hook_id: &'a str,
    pub status: &'a str,
    pub summary: &'a str,
    pub payload: &'a str,
    pub job_id: Option<&'a str>,
    pub workflow_job_id: Option<&'a str>,
}

pub fn json_object(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::Object(Default::default()))
}

/// A stored string list. A malformed or non-string value behaves like `[]`.
pub fn json_list(text: &str) -> Vec<String> {
    serde_json::from_str(text).unwrap_or_default()
}

#[derive(Clone, Debug)]
pub struct Schedule {
    pub id: String,
    pub team_id: String,
    pub name: String,
    pub target_kind: String,
    pub target_id: String,
    pub timezone: String,
    pub start_date: String,
    pub start_time: String,
    pub frequency: String,
    pub weekdays: String,
    pub end_kind: String,
    pub end_count: Option<i64>,
    pub end_date: Option<String>,
    pub enabled: bool,
    pub next_run_at: Option<String>,
    pub missed_at: Option<String>,
    pub occurrence_count: i64,
    pub created_by: String,
    pub updated_by: String,
    pub created_at: String,
    pub updated_at: String,
    pub launch_block: Option<String>,
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::indexing_slicing,
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        reason = "test modules use fixed fixture indices and long arrange blocks"
    )]
    use super::*;
    use crate::features::identity::store::{
        grant_manual_membership, insert_organization, insert_team, list_members, team_by_id,
        upsert_membership,
    };
    use crate::features::jobs::store::{insert_job, list_jobs};
    use crate::store::environments::{environment, insert_environment, list_environments};

    fn sample_job(id: &str, team_id: &str, name: &str, created_at: &str) -> Job {
        Job {
            id: id.to_string(),
            team_id: team_id.to_string(),
            template_id: Some("tpl".into()),
            workflow_job_id: None,
            workflow_node_id: None,
            name: name.to_string(),
            tool: "ansible".into(),
            status: "successful".into(),
            extra_vars: "{}".into(),
            launched_by: "tester".into(),
            trigger: "manual".into(),
            started_at: None,
            finished_at: Some(created_at.to_string()),
            created_at: created_at.to_string(),
            parameters: "{}".into(),
            failed_hosts: "[]".into(),
        }
    }

    fn job_database(prefix: &str) -> (std::path::PathBuf, Connection) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-{prefix}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = open(&dir.join("koreograf.db")).unwrap();
        (dir, conn)
    }

    #[test]
    fn job_list_pages_filters_and_counts_literally() {
        let (dir, conn) = job_database("job-list");
        let tools = ["ansible", "shell", "opentofu"];
        let statuses = ["failed", "successful", "running", "canceled"];
        let triggers = ["manual", "schedule", "hook", "workflow"];
        for index in 0..12 {
            let id = format!("job-{index:02}");
            let name = if index == 5 {
                "Odd 100% _quoted '\"".to_string()
            } else {
                format!("Deploy {index}")
            };
            let created = format!("2026-01-01T00:{:02}:00Z", index + 1);
            let mut job = sample_job(&id, "team", &name, &created);
            job.tool = tools[index % tools.len()].into();
            job.status = statuses[index % statuses.len()].into();
            job.trigger = triggers[index % triggers.len()].into();
            job.template_id = Some(if index % 2 == 0 { "tpl-a" } else { "tpl-b" }.into());
            if matches!(job.status.as_str(), "pending" | "running") {
                job.finished_at = None;
            }
            insert_job(&conn, &job).unwrap();
        }
        let mut foreign = sample_job("foreign", "other-team", "Deploy 99", "2026-01-01T00:59:00Z");
        foreign.status = "failed".into();
        foreign.trigger = "schedule".into();
        foreign.template_id = Some("tpl-a".into());
        insert_job(&conn, &foreign).unwrap();

        let list = |query: JobQuery| list_jobs(&conn, "team", &query).unwrap();
        let ids = |jobs: &[Job]| jobs.iter().map(|job| job.id.clone()).collect::<Vec<_>>();

        let (page, total) = list(JobQuery::default());
        assert_eq!(total, 12);
        assert_eq!(page.len(), 12);
        assert_eq!(page.first().unwrap().id, "job-11");

        let (page, total) = list(JobQuery {
            limit: 3,
            offset: 3,
            ..Default::default()
        });
        assert_eq!(total, 12);
        assert_eq!(ids(&page), vec!["job-08", "job-07", "job-06"]);

        let (page, total) = list(JobQuery {
            status: "failed".into(),
            ..Default::default()
        });
        assert_eq!(total, 3);
        assert!(page.iter().all(|job| job.status == "failed"));

        let (page, total) = list(JobQuery {
            tool: "shell".into(),
            ..Default::default()
        });
        assert_eq!(total, 4);
        assert!(page.iter().all(|job| job.tool == "shell"));

        let (page, total) = list(JobQuery {
            trigger: "schedule".into(),
            ..Default::default()
        });
        assert_eq!(total, 3);
        assert!(page.iter().all(|job| job.trigger == "schedule"));

        let (page, total) = list(JobQuery {
            template_id: "tpl-a".into(),
            ..Default::default()
        });
        assert_eq!(total, 6);
        assert!(page
            .iter()
            .all(|job| job.template_id.as_deref() == Some("tpl-a")));

        let (page, total) = list(JobQuery {
            status: "failed".into(),
            tool: "shell".into(),
            ..Default::default()
        });
        assert_eq!(total, 1);
        assert_eq!(page[0].id, "job-04");

        let (_, total) = list(JobQuery {
            since: "2026-01-01T00:08:00Z".into(),
            ..Default::default()
        });
        assert_eq!(total, 5);
        let (_, total) = list(JobQuery {
            until: "2026-01-01T00:04:00Z".into(),
            ..Default::default()
        });
        assert_eq!(total, 4);
        let (_, total) = list(JobQuery {
            since: "2026-01-01T00:03:00Z".into(),
            until: "2026-01-01T00:06:00Z".into(),
            ..Default::default()
        });
        assert_eq!(total, 4);

        for needle in ["odd", "100%", "_", "'", "\"", "DEPLOY"] {
            let (page, total) = list(JobQuery {
                q: needle.into(),
                ..Default::default()
            });
            let expected: usize = if needle == "DEPLOY" { 11 } else { 1 };
            assert_eq!(total as usize, expected, "{needle}");
            assert_eq!(page.len(), expected, "{needle}");
            assert!(page.iter().all(|job| job.team_id == "team"));
        }

        let (page, total) = list(JobQuery {
            q: "schedule".into(),
            status: "successful".into(),
            ..Default::default()
        });
        assert_eq!(total, 3);
        assert_eq!(page[0].id, "job-09");

        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn job_list_caps_the_limit() {
        let (dir, conn) = job_database("job-limit");
        for index in 0..105 {
            let id = format!("job-{index:03}");
            let created = format!("2026-01-{:02}T{:02}:00:00Z", index / 60 + 1, index % 60);
            let job = sample_job(&id, "team", &format!("Job {index}"), &created);
            insert_job(&conn, &job).unwrap();
        }
        let (page, total) = list_jobs(
            &conn,
            "team",
            &JobQuery {
                limit: 1_000,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(total, 105);
        assert_eq!(page.len(), 100);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_grant_leaves_an_ldap_membership() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-member-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = open(&dir.join("koreograf.db")).unwrap();
        insert_organization(&conn, "org", "Plattform", "").unwrap();
        insert_team(&conn, "team", "org", "Plattform", "", None).unwrap();
        crate::features::identity::store::insert_user(
            &conn, "user", "ada", "Ada", None, "ldap", false,
        )
        .unwrap();
        upsert_membership(&conn, "team", "user", "operator", "ldap").unwrap();
        let err = grant_manual_membership(&conn, "team", "user", "owner").unwrap_err();
        assert_eq!(
            err.to_string(),
            "the_membership_comes_from_ldap_or_active_directory"
        );
        let members = list_members(&conn, "team").unwrap();
        assert_eq!(members[0].role, "operator");
        assert_eq!(members[0].source, "ldap");
        grant_manual_membership(&conn, "team", "user", "viewer").unwrap_err();
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn sample_environment(
        id: &str,
        team_id: Option<&str>,
        organization_id: Option<&str>,
        name: &str,
    ) -> Environment {
        Environment {
            id: id.to_string(),
            team_id: team_id.map(str::to_string),
            organization_id: organization_id.map(str::to_string),
            name: name.to_string(),
            tool: "any".into(),
            image: "quay.io/example/ee:1".into(),
            pull_policy: "if_not_present".into(),
            network: String::new(),
            description: String::new(),
            created_at: now(),
            scope: String::new(),
            organization_name: String::new(),
            team_name: String::new(),
        }
    }

    #[test]
    fn environment_scopes_stay_with_the_team_that_can_see_them() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-env-scope-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = open(&dir.join("koreograf.db")).unwrap();
        insert_organization(&conn, "org-a", "Alpha", "").unwrap();
        insert_organization(&conn, "org-b", "Beta", "").unwrap();
        insert_team(&conn, "team-a", "org-a", "Alpha", "", None).unwrap();
        insert_team(&conn, "team-b", "org-a", "Betrieb", "", None).unwrap();
        insert_team(&conn, "team-c", "org-b", "Nacht", "", None).unwrap();
        insert_environment(&conn, &sample_environment("global", None, None, "Global")).unwrap();
        insert_environment(
            &conn,
            &sample_environment("org", None, Some("org-a"), "Orga"),
        )
        .unwrap();
        insert_environment(
            &conn,
            &sample_environment("private", Some("team-a"), None, "Privat"),
        )
        .unwrap();
        insert_environment(
            &conn,
            &sample_environment("both", Some("team-a"), Some("org-b"), "Beides"),
        )
        .unwrap();

        let team_a = team_by_id(&conn, "team-a").unwrap().unwrap();
        let team_b = team_by_id(&conn, "team-b").unwrap().unwrap();
        let team_c = team_by_id(&conn, "team-c").unwrap().unwrap();
        let names = |team: &Team| {
            list_environments(&conn, team)
                .unwrap()
                .into_iter()
                .map(|item| item.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&team_a), vec!["Global", "Orga", "Beides", "Privat"]);
        assert_eq!(names(&team_b), vec!["Global", "Orga"]);
        assert_eq!(names(&team_c), vec!["Global"]);

        let both = environment(&conn, "both").unwrap().unwrap();
        assert_eq!(both.scope, "team");
        assert_eq!(both.team_name, "Alpha");
        assert_eq!(both.organization_name, "");
        assert!(environment_visible(&both, &team_a));
        assert!(!environment_visible(&both, &team_b));
        assert!(!environment_visible(&both, &team_c));
        let org = environment(&conn, "org").unwrap().unwrap();
        assert_eq!(org.scope, "organization");
        assert_eq!(org.organization_name, "Alpha");
        assert!(environment_visible(&org, &team_b));
        assert!(!environment_visible(&org, &team_c));
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_migrations_end_at_the_supported_version() {
        assert_eq!(SQLITE_MIGRATIONS.last().unwrap().version, SCHEMA_VERSION);
        assert_eq!(POSTGRES_MIGRATIONS.last().unwrap().version, SCHEMA_VERSION);
    }

    #[test]
    fn the_session_touch_is_throttled_to_one_minute() {
        assert!(session_touch_due(None, "2026-01-01T00:02:00Z"));
        assert!(!session_touch_due(
            Some("2026-01-01T00:01:01Z"),
            "2026-01-01T00:02:00Z"
        ));
        assert!(session_touch_due(
            Some("2026-01-01T00:01:00Z"),
            "2026-01-01T00:02:00Z"
        ));
        assert!(session_touch_due(
            Some("2026-01-01T00:00:00Z"),
            "2026-01-01T00:02:00Z"
        ));
        assert!(session_touch_due(
            Some("not-a-time"),
            "2026-01-01T00:02:00Z"
        ));
        assert!(!session_touch_due(
            Some("2026-01-01T00:03:00Z"),
            "2026-01-01T00:02:00Z"
        ));
    }

    #[test]
    fn the_session_migration_backfills_identity_and_creation_time() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(META_TABLE).unwrap();
        apply_sqlite_migrations(&conn, &SQLITE_MIGRATIONS[..6]).unwrap();
        conn.execute(
            "INSERT INTO users (id, username, display_name, password_hash, auth_source,
                is_admin, disabled, created_at)
             VALUES ('user', 'user', 'User', NULL, 'local', 0, 0, '2020-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (token, user_id, expires_at)
             VALUES ('old-session', 'user', '2099-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        apply_sqlite_migrations(&conn, &SQLITE_MIGRATIONS[..7]).unwrap();
        let (id, created_at, last_seen_at): (String, String, Option<String>) = conn
            .query_row(
                "SELECT id, created_at, last_seen_at FROM sessions WHERE token = 'old-session'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        uuid::Uuid::parse_str(&id).expect("the backfilled id is a UUID");
        assert!(!created_at.is_empty());
        assert!(last_seen_at.is_none());
    }

    #[test]
    fn the_hashed_session_migration_deletes_old_sessions() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(META_TABLE).unwrap();
        apply_sqlite_migrations(&conn, &SQLITE_MIGRATIONS[..21]).unwrap();
        conn.execute(
            "INSERT INTO users (id, username, display_name, password_hash, auth_source,
                is_admin, disabled, created_at)
             VALUES ('user', 'user', 'User', NULL, 'local', 0, 0, '2020-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (token, user_id, expires_at)
             VALUES ('old-session', 'user', '2099-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        apply_sqlite_migrations(&conn, SQLITE_MIGRATIONS).unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0);
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn a_failing_migration_keeps_the_sqlite_version() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
        let migrations = [Migration {
            version: SCHEMA_VERSION + 1,
            name: "9999_broken",
            sql: "CREATE TABLE broken (id TEXT",
        }];
        assert!(apply_sqlite_migrations(&conn, &migrations).is_err());
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
        let tables: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'broken'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tables, 0);
    }

    #[test]
    fn the_expiry_migration_keeps_existing_tokens_valid() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(META_TABLE).unwrap();
        apply_sqlite_migrations(&conn, &SQLITE_MIGRATIONS[..5]).unwrap();
        conn.execute("PRAGMA foreign_keys = OFF", []).unwrap();
        conn.execute(
            "INSERT INTO users (id, username, display_name, password_hash, auth_source,
                is_admin, disabled, created_at)
             VALUES ('user', 'user', 'User', NULL, 'local', 0, 0, '2020-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO api_tokens (id, user_id, name, prefix, token_hash, created_at)
             VALUES ('token', 'user', 'Old token', 'koro_old', 'hash', '2020-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        ensure_schema(&conn).unwrap();
        let (expires, scope): (Option<String>, String) = conn
            .query_row(
                "SELECT expires_at, scope FROM api_tokens WHERE id = 'token'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(expires.is_none(), "an existing token was locked out");
        assert_eq!(scope, "write", "an existing token lost write access");
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn the_prompt_fields_migration_keeps_a_prompted_template_prompting() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        conn.execute("ALTER TABLE templates DROP COLUMN prompt_fields", [])
            .unwrap();
        conn.execute("ALTER TABLE templates DROP COLUMN group_id", [])
            .unwrap();
        conn.execute("ALTER TABLE templates DROP COLUMN fact_cache", [])
            .unwrap();
        conn.execute("ALTER TABLE templates DROP COLUMN notify_recipients", [])
            .unwrap();
        conn.execute("ALTER TABLE templates DROP COLUMN notify_events", [])
            .unwrap();
        conn.execute("ALTER TABLE workflows DROP COLUMN notify_recipients", [])
            .unwrap();
        conn.execute("ALTER TABLE workflows DROP COLUMN notify_events", [])
            .unwrap();
        conn.execute("ALTER TABLE sessions DROP COLUMN user_agent", [])
            .unwrap();
        conn.execute("ALTER TABLE sessions DROP COLUMN source", [])
            .unwrap();
        conn.execute("ALTER TABLE workflow_jobs DROP COLUMN graph", [])
            .unwrap();
        conn.execute("ALTER TABLE schedules DROP COLUMN fire_claim", [])
            .unwrap();
        conn.pragma_update(None, "user_version", 11).unwrap();
        conn.execute("PRAGMA foreign_keys = OFF", []).unwrap();
        conn.execute(
            "INSERT INTO templates (id, team_id, name, tool, created_at, prompt_on_launch)
             VALUES ('legacy', 'team', 'Legacy prompt', 'ansible', '2020-01-01T00:00:00Z', 1)",
            [],
        )
        .unwrap();
        ensure_schema(&conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
        let item = crate::features::projects::store::template(&conn, "legacy")
            .unwrap()
            .expect("migrated template");
        assert!(item.prompt_on_launch);
        assert_eq!(item.prompt_fields(), Vec::<String>::new());
        assert!(item.prompts_field("limit"));
        assert!(item.prompts_field("inventory"));
    }

    #[test]
    fn the_single_group_migration_keeps_one_group_per_template() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        conn.execute("ALTER TABLE templates DROP COLUMN group_id", [])
            .unwrap();
        conn.execute("ALTER TABLE templates DROP COLUMN fact_cache", [])
            .unwrap();
        conn.execute("ALTER TABLE templates DROP COLUMN notify_recipients", [])
            .unwrap();
        conn.execute("ALTER TABLE templates DROP COLUMN notify_events", [])
            .unwrap();
        conn.execute("ALTER TABLE workflows DROP COLUMN notify_recipients", [])
            .unwrap();
        conn.execute("ALTER TABLE workflows DROP COLUMN notify_events", [])
            .unwrap();
        conn.execute("ALTER TABLE sessions DROP COLUMN user_agent", [])
            .unwrap();
        conn.execute("ALTER TABLE sessions DROP COLUMN source", [])
            .unwrap();
        conn.execute("ALTER TABLE workflow_jobs DROP COLUMN graph", [])
            .unwrap();
        conn.execute("ALTER TABLE schedules DROP COLUMN fire_claim", [])
            .unwrap();
        conn.execute_batch(
            "DROP INDEX IF EXISTS idx_template_groups_team_position;
             CREATE TABLE template_group_members (
                template_id TEXT NOT NULL REFERENCES templates(id) ON DELETE CASCADE,
                group_id TEXT NOT NULL REFERENCES template_groups(id) ON DELETE CASCADE,
                PRIMARY KEY (template_id, group_id)
             );
             INSERT INTO teams (id, name, description, created_at)
                VALUES ('group-team', 'Group team', '', '2020-01-01T00:00:00Z');
             INSERT INTO template_groups (id, team_id, name, position) VALUES
                ('late', 'group-team', 'Late', 5),
                ('early', 'group-team', 'Early', 1),
                ('z-tie', 'group-team', 'Tie A', 1),
                ('a-tie', 'group-team', 'Tie B', 1);
             INSERT INTO templates (id, team_id, name, tool, created_at) VALUES
                ('multi', 'group-team', 'Multi', 'shell', '2020-01-01T00:00:00Z'),
                ('tie', 'group-team', 'Tie', 'shell', '2020-01-01T00:00:00Z'),
                ('one', 'group-team', 'One', 'shell', '2020-01-01T00:00:00Z'),
                ('none', 'group-team', 'None', 'shell', '2020-01-01T00:00:00Z');
             INSERT INTO template_group_members (template_id, group_id) VALUES
                ('multi', 'late'),
                ('multi', 'early'),
                ('tie', 'a-tie'),
                ('tie', 'z-tie'),
                ('one', 'late');",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 13).unwrap();
        ensure_schema(&conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
        let group = |id: &str| -> Option<String> {
            conn.query_row(
                "SELECT group_id FROM templates WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(group("multi").as_deref(), Some("early"));
        assert_eq!(group("tie").as_deref(), Some("z-tie"));
        assert_eq!(group("one").as_deref(), Some("late"));
        assert!(group("none").is_none());
        let members: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'table' AND name = 'template_group_members'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(members, 0);
    }

    #[test]
    fn the_invariants_migration_repairs_old_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(META_TABLE).unwrap();
        apply_sqlite_migrations(&conn, &SQLITE_MIGRATIONS[..17]).unwrap();
        conn.execute_batch(
            "INSERT INTO teams (id, name, description, created_at)
             VALUES ('old-team', 'Old team', '', '2020-01-01T00:00:00Z');
             INSERT INTO template_groups (id, team_id, name, position) VALUES
                ('late', 'old-team', 'Late', 5),
                ('tie', 'old-team', 'Tie', 5),
                ('early', 'old-team', 'Early', 0);
             INSERT INTO jobs (
                id, team_id, name, tool, status, launched_by, trigger, created_at, finished_at
             ) VALUES
                ('old-bogus', 'old-team', 'Bogus', 'shell', 'weird', 'admin', 'manual',
                 '2020-01-01T00:00:00Z', NULL),
                ('old-terminal', 'old-team', 'Terminal', 'shell', 'successful', 'admin',
                 'manual', '2020-01-02T00:00:00Z', NULL),
                ('old-open', 'old-team', 'Open', 'shell', 'pending', 'admin', 'manual',
                 '2020-01-03T00:00:00Z', '2020-01-03T00:01:00Z');
             INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at
             ) VALUES
                ('old-run-bogus', NULL, 'old-team', 'Bogus', 'weird', '{}', 'admin',
                 'manual', '2020-01-01T00:00:00Z', NULL),
                ('old-run-terminal', NULL, 'old-team', 'Terminal', 'failed', '{}', 'admin',
                 'manual', '2020-01-02T00:00:00Z', NULL),
                ('old-run-open', NULL, 'old-team', 'Open', 'running', '{}', 'admin',
                 'manual', '2020-01-03T00:00:00Z', '2020-01-03T00:01:00Z');
             INSERT INTO workflow_nodes (workflow_job_id, node_id, phase, job_id)
             VALUES ('old-run-bogus', 'node', 'weird', NULL);",
        )
        .unwrap();
        apply_sqlite_migrations(&conn, SQLITE_MIGRATIONS).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
        let value =
            |sql: &str| -> Option<String> { conn.query_row(sql, [], |row| row.get(0)).unwrap() };
        assert_eq!(
            value("SELECT status FROM jobs WHERE id = 'old-bogus'").as_deref(),
            Some("failed")
        );
        assert!(value("SELECT finished_at FROM jobs WHERE id = 'old-bogus'").is_some());
        assert_eq!(
            value("SELECT finished_at FROM jobs WHERE id = 'old-terminal'").as_deref(),
            Some("2020-01-02T00:00:00Z")
        );
        assert!(value("SELECT finished_at FROM jobs WHERE id = 'old-open'").is_none());
        assert_eq!(
            value("SELECT status FROM workflow_jobs WHERE id = 'old-run-bogus'").as_deref(),
            Some("failed")
        );
        assert!(
            value("SELECT finished_at FROM workflow_jobs WHERE id = 'old-run-bogus'").is_some()
        );
        assert_eq!(
            value("SELECT finished_at FROM workflow_jobs WHERE id = 'old-run-terminal'").as_deref(),
            Some("2020-01-02T00:00:00Z")
        );
        assert!(value("SELECT finished_at FROM workflow_jobs WHERE id = 'old-run-open'").is_none());
        assert_eq!(
            value("SELECT phase FROM workflow_nodes WHERE node_id = 'node'").as_deref(),
            Some("skipped")
        );
        let positions: Vec<i64> = conn
            .prepare(
                "SELECT position FROM template_groups WHERE team_id = 'old-team' ORDER BY position",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(positions, vec![0, 1, 2]);
    }

    #[test]
    fn the_workflow_run_graph_migration_copies_the_current_workflow_graph() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(META_TABLE).unwrap();
        apply_sqlite_migrations(&conn, &SQLITE_MIGRATIONS[..25]).unwrap();
        conn.execute_batch(
            "INSERT INTO teams (id, name, description, created_at)
             VALUES ('snap-team', 'Snap team', '', '2020-01-01T00:00:00Z');
             INSERT INTO workflows (
                id, team_id, name, description, graph, created_at, admin_saved, version,
                notify_recipients, notify_events
             ) VALUES (
                'snap-wf', 'snap-team', 'Snap', '',
                '{\"nodes\":[{\"id\":\"a\",\"template_id\":\"t\",\"name\":\"A\"}],\"edges\":[]}',
                '2020-01-01T00:00:00Z', 1, 1, '[]', 'failed'
             );
             INSERT INTO workflows (
                id, team_id, name, description, graph, created_at, admin_saved, version,
                notify_recipients, notify_events
             ) VALUES (
                'snap-empty', 'snap-team', 'Empty', '', '{}',
                '2020-01-01T00:00:00Z', 1, 1, '[]', 'failed'
             );
             INSERT INTO workflow_jobs (
                id, workflow_id, team_id, name, status, extra_vars, launched_by, trigger,
                created_at, finished_at
             ) VALUES
                ('snap-run', 'snap-wf', 'snap-team', 'Snap', 'successful', '{}', 'admin',
                 'manual', '2020-01-01T00:00:00Z', '2020-01-01T00:01:00Z'),
                ('snap-empty-run', 'snap-empty', 'snap-team', 'Empty', 'successful', '{}',
                 'admin', 'manual', '2020-01-01T00:00:00Z', '2020-01-01T00:01:00Z'),
                ('snap-orphan', NULL, 'snap-team', 'Orphan', 'failed', '{}', 'admin',
                 'manual', '2020-01-01T00:00:00Z', '2020-01-01T00:01:00Z');",
        )
        .unwrap();
        apply_sqlite_migrations(&conn, SQLITE_MIGRATIONS).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
        let graph: String = conn
            .query_row(
                "SELECT graph FROM workflow_jobs WHERE id = 'snap-run'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            graph,
            "{\"nodes\":[{\"id\":\"a\",\"template_id\":\"t\",\"name\":\"A\"}],\"edges\":[]}"
        );
        let empty: String = conn
            .query_row(
                "SELECT graph FROM workflow_jobs WHERE id = 'snap-empty-run'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(empty, "{\"nodes\":[],\"edges\":[]}");
        let orphan: String = conn
            .query_row(
                "SELECT graph FROM workflow_jobs WHERE id = 'snap-orphan'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(orphan, "{}");
    }

    #[test]
    fn a_version_one_database_without_the_baseline_marker_is_refused() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-baseline-marker-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("koreograf.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(SQLITE_MIGRATIONS[0].sql).unwrap();
            conn.pragma_update(None, "user_version", BASELINE_VERSION)
                .unwrap();
        }
        let err = match open(&path) {
            Ok(_) => panic!("a pre-baseline database must not open"),
            Err(err) => err,
        };
        assert!(
            err.to_string().contains("0.1.0-alpha.13"),
            "the error names the minimum upgrade release: {err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn foreign_keys_are_on_for_writer_and_reader_connections() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-foreign-keys-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("koreograf.db");
        let writer = open(&path).unwrap();
        let reader = open_reader(&path).unwrap();
        let enabled = |conn: &Connection| -> i64 {
            conn.query_row("PRAGMA foreign_keys", [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(enabled(&writer), 1);
        assert_eq!(enabled(&reader), 1);
        drop(writer);
        drop(reader);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn invariant_test_names(table: &str) -> Vec<String> {
        let mut names = Vec::new();
        for line in table.lines() {
            if !line.starts_with("| ") || line.starts_with("| ---") || line.starts_with("| #") {
                continue;
            }
            let Some(test) = line.split('|').nth(4) else {
                continue;
            };
            for token in test.split('`').skip(1).step_by(2) {
                let is_name = token.contains('_')
                    && token
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
                if is_name {
                    names.push(token.to_string());
                }
            }
        }
        names
    }

    fn rust_sources(dir: &Path) -> String {
        let mut pending = vec![dir.to_path_buf()];
        let mut text = String::new();
        while let Some(path) = pending.pop() {
            let Ok(entries) = fs::read_dir(&path) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    text.push_str(&fs::read_to_string(&path).unwrap());
                }
            }
        }
        text
    }

    fn source_defines_test(source: &str, name: &str) -> bool {
        let needle = format!("fn {name}");
        source.match_indices(&needle).any(|(index, _)| {
            source[index + needle.len()..]
                .chars()
                .next()
                .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_')
        })
    }

    #[test]
    fn every_invariant_test_name_exists_in_the_source() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let table = fs::read_to_string(root.join("docs/invariants.md")).unwrap();
        let names = invariant_test_names(&table);
        assert!(
            names.len() > 20,
            "the invariant table should name many tests, found {}",
            names.len()
        );
        let source = format!(
            "{}{}",
            rust_sources(&root.join("src")),
            rust_sources(&root.join("tests"))
        );
        for name in names {
            assert!(
                source_defines_test(&source, &name),
                "docs/invariants.md names a missing test: {name}"
            );
        }
    }

    #[test]
    fn a_test_name_prefix_does_not_count_as_the_full_name() {
        let source = "    fn sample_test() {}";
        assert!(source_defines_test(source, "sample_test"));
        assert!(!source_defines_test(source, "sample"));
    }

    #[test]
    fn stored_timestamps_keep_the_utc_second_format() {
        let at: jiff::Timestamp = "2026-03-29T01:30:00Z".parse().expect("timestamp");
        assert_eq!(stored(at), "2026-03-29T01:30:00Z");
        let earlier: jiff::Timestamp = "2026-03-29T00:30:00Z".parse().expect("timestamp");
        assert_eq!(at.duration_since(earlier).as_secs(), 3_600);
        assert_eq!(stored(jiff::Timestamp::now()).len(), 20);
        let cutoff = minus_days(1).expect("cutoff");
        assert_eq!(cutoff.len(), 20);
        assert!(cutoff < now());
        let offset: jiff::Timestamp = "2026-03-29T03:30:00+02:00".parse().expect("timestamp");
        assert_eq!(stored(offset), "2026-03-29T01:30:00Z");
    }
}
