use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use deadpool_postgres::{Manager, ManagerConfig, Pool};
use rusqlite::Connection;
use rustls::pki_types::pem::PemObject;
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Row};

use crate::config::{DatabaseConfig, PostgresConfig, SslMode};
use crate::db::{
    self, ApiToken, ApiTokenTimes, Credential, CredentialUsage, Delivery, Environment, Hook,
    Inventory, InventorySource, InventorySync, Job, JobEvent, JobQuery, MailDelivery, Member,
    NewDelivery, NewMailDelivery, Organization, Project, Schedule, ServiceAccount, Session, Team,
    Template, TemplateGroup, TemplateGroupDraft, User, UserMembership, Workflow, WorkflowJob,
    WorkflowNodeRow,
};
use crate::error::{ApiError, AppResult};
use crate::features::activity::{self as activity, Activity, ActivityQuery};
use crate::features::credentials;
use crate::features::identity::store as identity_store;
use crate::features::inventories;
use crate::features::jobs;
use crate::features::projects;
use crate::features::schedules;
use crate::features::workflows;
use crate::http::require_name;
use crate::store;
use uuid::Uuid;

const SCHEDULE_LOCK_KEY: i64 = 0x004B4F52454F4752;

pub(crate) struct ScheduleLease {
    _connection: Option<Client>,
}

struct PgClient(deadpool_postgres::Client);

impl PgClient {
    async fn query(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>, tokio_postgres::Error> {
        let statement = self.0.prepare_cached(sql).await?;
        self.0.query(&statement, params).await
    }

    async fn query_one(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Row, tokio_postgres::Error> {
        let statement = self.0.prepare_cached(sql).await?;
        self.0.query_one(&statement, params).await
    }

    async fn query_opt(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Row>, tokio_postgres::Error> {
        let statement = self.0.prepare_cached(sql).await?;
        self.0.query_opt(&statement, params).await
    }

    async fn execute(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, tokio_postgres::Error> {
        let statement = self.0.prepare_cached(sql).await?;
        self.0.execute(&statement, params).await
    }

    async fn transaction(&mut self) -> Result<PgTransaction<'_>, tokio_postgres::Error> {
        Ok(PgTransaction(self.0.transaction().await?))
    }

    fn inner(&self) -> &deadpool_postgres::Client {
        &self.0
    }
}

impl Deref for PgClient {
    type Target = deadpool_postgres::Client;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for PgClient {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

struct PgTransaction<'a>(deadpool_postgres::Transaction<'a>);

impl PgTransaction<'_> {
    async fn query(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>, tokio_postgres::Error> {
        let statement = self.0.prepare_cached(sql).await?;
        self.0.query(&statement, params).await
    }

    async fn query_opt(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Row>, tokio_postgres::Error> {
        let statement = self.0.prepare_cached(sql).await?;
        self.0.query_opt(&statement, params).await
    }

    async fn execute(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, tokio_postgres::Error> {
        let statement = self.0.prepare_cached(sql).await?;
        self.0.execute(&statement, params).await
    }

    async fn commit(self) -> Result<(), tokio_postgres::Error> {
        self.0.commit().await
    }

    fn inner(&self) -> &deadpool_postgres::Transaction<'_> {
        &self.0
    }
}

pub(crate) trait Backend: Send + Sync {
    fn engine(&self) -> &'static str;
    fn try_schedule_lock(&self) -> AppResult<Option<ScheduleLease>>;
    fn sqlite(&self) -> Option<&Mutex<Connection>>;
    fn export_sqlite(&self, dest: &Path) -> AppResult<()>;
    fn restore_sqlite(&self, source: &Path) -> AppResult<()>;
    fn busy(&self) -> AppResult<bool>;
    fn pending_jobs(&self) -> AppResult<i64>;
    fn team_jobs_busy(&self, team_id: &str) -> AppResult<bool>;
    fn ping(&self) -> AppResult<()>;
    /// True when credentials or saved settings already store ciphertext.
    fn has_encrypted_secrets(&self) -> AppResult<bool>;
    fn settings_rows(&self) -> AppResult<HashMap<String, String>>;
    fn set_setting(&self, key: &str, value: &str) -> AppResult<()>;
    fn count_teams(&self) -> AppResult<i64>;
    fn seed_state(&self, key: &str) -> AppResult<Option<String>>;
    fn set_seed_state(&self, key: &str, value: &str) -> AppResult<()>;
    fn user_by_username(&self, username: &str) -> AppResult<Option<User>>;
    fn user_by_session(&self, token: &str) -> AppResult<Option<User>>;
    fn user_by_api_token(&self, token_hash: &str) -> AppResult<Option<User>>;
    fn user_by_api_token_peek(&self, token_hash: &str) -> AppResult<Option<User>>;
    fn api_token_read_only(&self, token_hash: &str) -> AppResult<bool>;
    fn create_session(
        &self,
        token: &str,
        user_id: &str,
        user_agent: Option<&str>,
        source: Option<&str>,
    ) -> AppResult<()>;
    fn delete_session(&self, token: &str) -> AppResult<()>;
    fn purge_sessions(&self) -> AppResult<()>;
    fn session_id(&self, token: &str) -> AppResult<Option<String>>;
    fn list_sessions(&self, user_id: &str) -> AppResult<Vec<Session>>;
    fn revoke_session(&self, id: &str, user_id: &str) -> AppResult<bool>;
    fn insert_user(
        &self,
        id: &str,
        username: &str,
        display_name: &str,
        password_hash: Option<&str>,
        auth_source: &str,
        is_admin: bool,
    ) -> AppResult<()>;
    fn user_by_id(&self, id: &str) -> AppResult<Option<User>>;
    fn list_users(&self) -> AppResult<Vec<(User, i64)>>;
    fn insert_service_account(
        &self,
        id: &str,
        username: &str,
        display_name: &str,
        created_by: &str,
    ) -> AppResult<()>;
    fn service_account_by_id(&self, id: &str) -> AppResult<Option<ServiceAccount>>;
    fn list_service_accounts(&self, user_id: &str, admin: bool) -> AppResult<Vec<ServiceAccount>>;
    fn update_profile(
        &self,
        id: &str,
        display_name: &str,
        email: Option<&str>,
        password_hash: Option<&str>,
    ) -> AppResult<()>;
    fn set_password_hash(
        &self,
        id: &str,
        expected_hash: &str,
        password_hash: &str,
    ) -> AppResult<bool>;
    fn set_user_email(&self, id: &str, email: Option<&str>) -> AppResult<()>;
    fn update_user(
        &self,
        id: &str,
        display_name: &str,
        is_admin: bool,
        disabled: bool,
        password_hash: Option<&str>,
    ) -> AppResult<()>;
    fn update_user_guarded(
        &self,
        id: &str,
        display_name: &str,
        is_admin: bool,
        disabled: bool,
        password_hash: Option<&str>,
    ) -> AppResult<bool>;
    fn delete_user_sessions(&self, user_id: &str) -> AppResult<()>;
    fn delete_other_user_sessions(&self, user_id: &str, keep_session_id: &str) -> AppResult<()>;
    fn delete_user(&self, id: &str) -> AppResult<bool>;
    fn delete_user_guarded(&self, id: &str) -> AppResult<bool>;
    fn create_api_token(
        &self,
        id: &str,
        user_id: &str,
        name: &str,
        prefix: &str,
        token_hash: &str,
        times: &ApiTokenTimes,
    ) -> AppResult<()>;
    fn list_api_tokens(&self, user_id: &str) -> AppResult<Vec<ApiToken>>;
    fn delete_api_token(&self, id: &str, user_id: &str) -> AppResult<bool>;
    fn list_teams_for_user(&self, user_id: &str, admin: bool) -> AppResult<Vec<(Team, String)>>;
    fn list_user_memberships(&self, user_id: &str) -> AppResult<Vec<UserMembership>>;
    fn replace_settings(&self, rows: &[(String, String)]) -> AppResult<()>;
    fn environment(&self, id: &str) -> AppResult<Option<Environment>>;
    fn global_environments(&self) -> AppResult<Vec<Environment>>;
    fn team_by_id(&self, id: &str) -> AppResult<Option<Team>>;
    fn role_of(&self, team_id: &str, user_id: &str) -> AppResult<Option<String>>;
    fn insert_team(
        &self,
        id: &str,
        organization_id: &str,
        name: &str,
        description: &str,
        ldap_group: Option<&str>,
    ) -> AppResult<()>;
    fn update_team(
        &self,
        id: &str,
        name: &str,
        description: &str,
        ldap_group: Option<&str>,
    ) -> AppResult<()>;
    fn set_team_organization(&self, team_id: &str, organization_id: &str) -> AppResult<()>;
    fn insert_organization(&self, id: &str, name: &str, description: &str) -> AppResult<()>;
    fn update_organization(&self, id: &str, name: &str, description: &str) -> AppResult<()>;
    fn organization(&self, id: &str) -> AppResult<Option<Organization>>;
    fn organization_by_name(&self, name: &str) -> AppResult<Option<Organization>>;
    fn list_organizations(&self, user_id: &str, admin: bool) -> AppResult<Vec<Organization>>;
    fn teams_in_organization(&self, organization_id: &str) -> AppResult<Vec<Team>>;
    fn teams_with_ldap(&self) -> AppResult<Vec<Team>>;
    fn upsert_membership(
        &self,
        team_id: &str,
        user_id: &str,
        role: &str,
        source: &str,
    ) -> AppResult<()>;
    fn grant_manual_membership(&self, team_id: &str, user_id: &str, role: &str) -> AppResult<()>;
    fn list_members(&self, team_id: &str) -> AppResult<Vec<Member>>;
    fn delete_membership(&self, team_id: &str, user_id: &str) -> AppResult<()>;
    fn delete_ldap_membership(&self, team_id: &str, user_id: &str) -> AppResult<()>;
    fn list_projects(&self, team_id: &str) -> AppResult<Vec<Project>>;
    fn project(&self, id: &str) -> AppResult<Option<Project>>;
    fn project_visible(&self, id: &str, team_id: &str) -> AppResult<bool>;
    fn insert_project(&self, project: &Project) -> AppResult<()>;
    fn delete_project(&self, id: &str, team_id: &str) -> AppResult<()>;
    fn set_project_details(
        &self,
        id: &str,
        name: &str,
        source_type: &str,
        source: &str,
        revision: &str,
    ) -> AppResult<()>;
    fn set_project_organization(&self, id: &str, organization_id: &str) -> AppResult<()>;
    fn replace_project_teams(&self, project_id: &str, team_ids: &[String]) -> AppResult<()>;
    fn set_project_credential(&self, id: &str, credential_id: Option<&str>) -> AppResult<()>;
    fn set_project_admin_saved(&self, id: &str, admin_saved: bool) -> AppResult<()>;
    fn set_project_sync_success(&self, id: &str, at: &str, commit: &str, by: &str)
        -> AppResult<()>;
    fn set_project_sync_failed(&self, id: &str, by: &str) -> AppResult<()>;
    fn list_inventories(&self, team_id: &str) -> AppResult<Vec<Inventory>>;
    fn count_inventories(&self, team_id: &str) -> AppResult<i64>;
    fn failed_inventory_syncs(&self, team_id: &str) -> AppResult<Vec<InventorySync>>;
    fn inventory(&self, id: &str) -> AppResult<Option<Inventory>>;
    fn insert_inventory(
        &self,
        item: &Inventory,
        sources: &[InventorySource],
        refresh: bool,
    ) -> AppResult<()>;
    fn update_inventory(&self, id: &str, team_id: &str, name: &str, body: &str) -> AppResult<()>;
    fn set_inventory_admin_saved(&self, id: &str, admin_saved: bool) -> AppResult<()>;
    fn set_inventory_body(&self, id: &str, team_id: &str, body: &str) -> AppResult<()>;
    fn list_inventory_sources(&self, inventory_id: &str) -> AppResult<Vec<InventorySource>>;
    fn inventory_source(&self, id: &str) -> AppResult<Option<InventorySource>>;
    fn add_inventory_source(
        &self,
        inventory_id: &str,
        source: &InventorySource,
        admin_saved: bool,
    ) -> AppResult<()>;
    fn set_inventory_source_body(&self, id: &str, body: &str) -> AppResult<()>;
    fn update_inventory_source(&self, source: &InventorySource, admin_saved: bool)
        -> AppResult<()>;
    fn delete_inventory_source(
        &self,
        id: &str,
        inventory_id: &str,
        admin_saved: bool,
    ) -> AppResult<()>;
    fn refresh_inventory_summary(&self, inventory_id: &str) -> AppResult<()>;
    fn constructed_inputs(&self, inventory_id: &str) -> AppResult<Vec<String>>;
    fn set_constructed_inputs(&self, inventory_id: &str, input_ids: &[String]) -> AppResult<()>;
    fn constructed_using_inventory(
        &self,
        inventory_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<String>>;
    fn sync_inventory_sources(
        &self,
        inventory_id: &str,
        bodies: &[(String, String, String)],
        admin_saved: bool,
        at: &str,
        by: &str,
    ) -> AppResult<()>;
    fn set_inventory_sync_failed(&self, inventory_id: &str, by: &str) -> AppResult<()>;
    fn delete_inventory(&self, id: &str, team_id: &str) -> AppResult<()>;
    fn templates_using_inventory(
        &self,
        inventory_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<String>>;
    fn workflows_using_inventory(
        &self,
        inventory_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<String>>;
    fn workflows_using_template(&self, template_id: &str, team_id: &str) -> AppResult<Vec<String>>;
    fn workflows_using_credential(
        &self,
        credential_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<String>>;
    fn hooks_using_template(&self, template_id: &str, team_id: &str) -> AppResult<Vec<String>>;
    fn hooks_using_workflow(&self, workflow_id: &str, team_id: &str) -> AppResult<Vec<String>>;
    fn list_credentials(&self, team_id: &str) -> AppResult<Vec<Credential>>;
    fn list_credential_secrets(&self, team_id: &str) -> AppResult<Vec<Credential>>;
    fn credential(&self, id: &str) -> AppResult<Option<Credential>>;
    fn insert_credential(&self, item: &Credential) -> AppResult<()>;
    fn update_credential(&self, item: &Credential) -> AppResult<()>;
    fn delete_credential(&self, id: &str, team_id: &str) -> AppResult<()>;
    fn credential_usages(
        &self,
        credential_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<CredentialUsage>>;
    fn list_environments(&self, team_id: &str) -> AppResult<Vec<Environment>>;
    fn insert_environment(&self, item: &Environment) -> AppResult<()>;
    fn update_environment(&self, item: &Environment) -> AppResult<()>;
    fn delete_environment(&self, id: &str) -> AppResult<()>;
    fn list_templates(&self, team_id: &str) -> AppResult<Vec<Template>>;
    fn template(&self, id: &str) -> AppResult<Option<Template>>;
    fn insert_template(&self, item: &Template, credential_ids: &[String]) -> AppResult<()>;
    fn update_template(&self, item: &Template, credential_ids: &[String]) -> AppResult<()>;
    fn delete_template(&self, id: &str, team_id: &str) -> AppResult<()>;
    fn template_credential_ids(&self, template_id: &str) -> AppResult<Vec<String>>;
    fn list_template_credential_links(&self, team_id: &str) -> AppResult<Vec<(String, String)>>;
    fn list_template_groups(&self, team_id: &str) -> AppResult<Vec<TemplateGroup>>;
    fn template_group(&self, id: &str) -> AppResult<Option<TemplateGroup>>;
    fn insert_template_group(&self, item: &TemplateGroup) -> AppResult<()>;
    fn update_template_group(&self, item: &TemplateGroup) -> AppResult<()>;
    fn delete_template_group(&self, id: &str, team_id: &str) -> AppResult<()>;
    fn replace_template_groups(
        &self,
        team_id: &str,
        items: &[TemplateGroupDraft],
    ) -> AppResult<Vec<TemplateGroup>>;
    fn list_hooks(&self, team_id: &str) -> AppResult<Vec<Hook>>;
    fn hook(&self, id: &str) -> AppResult<Option<Hook>>;
    fn insert_hook(&self, item: &Hook) -> AppResult<()>;
    fn update_hook(&self, item: &Hook) -> AppResult<()>;
    fn delete_hook(&self, id: &str, team_id: &str) -> AppResult<()>;
    fn list_deliveries(&self, team_id: &str, limit: i64) -> AppResult<Vec<Delivery>>;
    fn insert_delivery(&self, item: &NewDelivery<'_>) -> AppResult<()>;
    fn prune_hook_deliveries(&self, cutoff: &str, keep: i64, limit: i64) -> AppResult<usize>;
    fn list_mail_deliveries(&self, team_id: &str, limit: i64) -> AppResult<Vec<MailDelivery>>;
    fn insert_mail_delivery(&self, item: &NewMailDelivery<'_>) -> AppResult<()>;
    fn prune_mail_deliveries(&self, cutoff: &str, keep: i64, limit: i64) -> AppResult<usize>;
    fn insert_activity(&self, item: &Activity) -> AppResult<()>;
    fn list_activity(
        &self,
        team_id: &str,
        query: &ActivityQuery,
    ) -> AppResult<(Vec<Activity>, i64)>;
    fn prune_activity(&self, team_id: &str, keep: i64) -> AppResult<()>;
    fn job(&self, id: &str) -> AppResult<Option<Job>>;
    fn open_jobs_for_workflow_run(&self, workflow_job_id: &str) -> AppResult<Vec<String>>;
    fn open_jobs_for_workflow(&self, workflow_id: &str, team_id: &str) -> AppResult<Vec<String>>;
    fn list_jobs(&self, team_id: &str, query: &JobQuery) -> AppResult<(Vec<Job>, i64)>;
    fn glance_jobs(
        &self,
        team_id: &str,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<jobs::store::GlanceJobs>;
    fn glance_hosts(
        &self,
        team_id: &str,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<jobs::store::GlanceHosts>;
    fn insert_job(&self, item: &Job) -> AppResult<()>;
    fn mark_running(&self, id: &str) -> AppResult<bool>;
    fn set_failed_hosts(&self, id: &str, failed_hosts: &str) -> AppResult<()>;
    fn set_job_parameters(&self, id: &str, parameters: &str) -> AppResult<()>;
    fn finish_job(&self, id: &str, status: &str) -> AppResult<bool>;
    fn prune_job_logs(&self, cutoff: &str, limit: i64) -> AppResult<jobs::store::PrunedJobLogs>;
    fn prune_workflow_runs(
        &self,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<workflows::store::PrunedWorkflowRuns>;
    fn reconcile_interrupted(&self, line: &str) -> AppResult<jobs::store::Interrupted>;
    fn insert_event(&self, job_id: &str, stream: &str, line: &str) -> AppResult<()>;
    fn insert_events(&self, job_id: &str, events: &[jobs::store::NewEvent<'_>]) -> AppResult<()>;
    fn events_after(&self, job_id: &str, after: i64, limit: i64) -> AppResult<Vec<JobEvent>>;
    fn events_all_after(&self, job_id: &str, after: i64, limit: i64) -> AppResult<Vec<JobEvent>>;
    fn ansible_events_after(
        &self,
        job_id: &str,
        after: i64,
        limit: i64,
    ) -> AppResult<Vec<JobEvent>>;
    fn tofu_events_after(&self, job_id: &str, after: i64, limit: i64) -> AppResult<Vec<JobEvent>>;
    fn events_count_between(&self, job_id: &str, after: i64, before: i64) -> AppResult<i64>;
    fn events_bytes(&self, job_id: &str) -> AppResult<i64>;
    fn events_last(&self, job_id: &str, limit: i64) -> AppResult<Vec<JobEvent>>;
    fn insert_host_results(
        &self,
        job_id: &str,
        team_id: &str,
        inventory_id: Option<&str>,
        runs: &[db::HostRun],
        at: &str,
    ) -> AppResult<()>;
    fn host_history(
        &self,
        team_id: &str,
        inventory_id: &str,
        host: &str,
        limit: i64,
        offset: i64,
    ) -> AppResult<(Vec<db::HostHistoryEntry>, i64)>;
    fn workflow_job(&self, id: &str) -> AppResult<Option<WorkflowJob>>;
    fn list_workflow_jobs(
        &self,
        team_id: &str,
        workflow_id: &str,
        limit: i64,
    ) -> AppResult<Vec<WorkflowJob>>;
    fn active_workflow_runs(&self, workflow_id: &str, team_id: &str) -> AppResult<Vec<String>>;
    fn glance_workflow_runs(
        &self,
        team_id: &str,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<workflows::store::GlanceWorkflowRuns>;
    fn insert_workflow_job(&self, item: &WorkflowJob) -> AppResult<()>;
    fn set_workflow_status(&self, id: &str, status: &str, finish: bool) -> AppResult<bool>;
    fn insert_workflow_node(&self, workflow_job_id: &str, node_id: &str) -> AppResult<()>;
    fn set_workflow_node(
        &self,
        workflow_job_id: &str,
        node_id: &str,
        phase: &str,
        job_id: Option<&str>,
    ) -> AppResult<()>;
    fn workflow_nodes(&self, workflow_job_id: &str) -> AppResult<Vec<WorkflowNodeRow>>;
    fn recent_jobs(&self, team_id: &str, limit: i64) -> AppResult<Vec<Job>>;
    fn recent_launched_templates(
        &self,
        team_id: &str,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<Vec<jobs::store::LaunchedTemplate>>;
    fn dashboard_activity(
        &self,
        team_id: &str,
        from: &str,
        to: &str,
        buckets: &[String],
    ) -> AppResult<jobs::store::DashboardActivity>;
    fn import_report(&self) -> AppResult<Option<serde_json::Value>>;
    fn first_workflow(&self, team_id: &str) -> AppResult<Option<Workflow>>;
    fn first_hook(&self, team_id: &str) -> AppResult<Option<Hook>>;
    fn list_workflows(&self, team_id: &str) -> AppResult<Vec<Workflow>>;
    fn workflow(&self, id: &str) -> AppResult<Option<Workflow>>;
    fn insert_workflow(&self, item: &Workflow) -> AppResult<()>;
    fn update_workflow(&self, item: &Workflow, expected_version: Option<i64>) -> AppResult<()>;
    fn delete_workflow(&self, id: &str, team_id: &str) -> AppResult<()>;
    fn workflow_team(&self, id: &str) -> AppResult<Option<String>>;
    fn list_team_schedules(&self, team_id: &str) -> AppResult<Vec<(Schedule, String)>>;
    fn schedule(&self, id: &str) -> AppResult<Option<Schedule>>;
    fn list_schedules(&self, kind: &str, target_id: &str) -> AppResult<Vec<Schedule>>;
    fn insert_schedule(&self, item: &Schedule) -> AppResult<()>;
    fn update_schedule(&self, item: &Schedule) -> AppResult<()>;
    fn delete_schedule(&self, id: &str, team_id: &str) -> AppResult<()>;
    fn set_schedule_enabled(
        &self,
        id: &str,
        team_id: &str,
        enabled: bool,
        next_run_at: Option<&str>,
        occurrence_count: i64,
    ) -> AppResult<()>;
    fn claim_missed(&self, id: &str, team_id: &str) -> AppResult<Option<String>>;
    fn restore_missed(&self, id: &str, team_id: &str, missed_at: &str) -> AppResult<()>;
    fn due_schedules(&self, now: &str) -> AppResult<Vec<Schedule>>;
    fn claim_schedule(&self, id: &str, expected_next_run_at: &str) -> AppResult<bool>;
    fn release_schedule_claim(&self, id: &str, expected_next_run_at: &str) -> AppResult<()>;
    fn clear_schedule_claims(&self) -> AppResult<()>;
    fn finish_schedule_claim(
        &self,
        id: &str,
        expected_next_run_at: &str,
        next_run_at: Option<&str>,
        occurrence_count: i64,
    ) -> AppResult<bool>;
    fn advance_schedule(
        &self,
        id: &str,
        expected_next_run_at: &str,
        next_run_at: Option<&str>,
        occurrence_count: i64,
    ) -> AppResult<bool>;
    fn note_miss(&self, id: &str, missed_at: Option<&str>) -> AppResult<()>;
    fn set_launch_block(&self, id: &str, reason: Option<&str>) -> AppResult<()>;
}

pub(crate) fn open(database: &DatabaseConfig, data_dir: &Path) -> anyhow::Result<Box<dyn Backend>> {
    match database {
        DatabaseConfig::Sqlite => Ok(Box::new(SqliteBackend::open(&sqlite_path(data_dir))?)),
        DatabaseConfig::Postgres(config) => Ok(Box::new(PostgresBackend::open(config)?)),
    }
}

const SQLITE_READERS: usize = 8;

pub(crate) struct SqliteBackend {
    readers: Option<ReadPool>,
    conn: Mutex<Connection>,
}

impl SqliteBackend {
    fn open(path: &Path) -> AppResult<Self> {
        let conn = db::open(path)?;
        Ok(Self {
            conn: Mutex::new(conn),
            readers: Some(ReadPool::open(path)?),
        })
    }

    #[cfg(any(test, feature = "test-helpers"))]
    pub(crate) fn in_memory() -> AppResult<Self> {
        let conn = Connection::open_in_memory()?;
        db::ensure_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            readers: None,
        })
    }

    fn with_read<T>(&self, f: impl FnOnce(&Connection) -> AppResult<T>) -> AppResult<T> {
        let Some(pool) = &self.readers else {
            let conn = lock(&self.conn)?;
            return f(&conn);
        };
        blocking(|| {
            let guard = pool.acquire()?;
            let conn = guard.connection()?;
            f(conn)
        })
    }

    fn try_with_write<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> AppResult<T>,
    ) -> AppResult<Option<T>> {
        blocking(|| match self.conn.try_lock() {
            Ok(mut conn) => f(&mut conn).map(Some),
            Err(std::sync::TryLockError::WouldBlock) => Ok(None),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                Err(ApiError::Internal("database lock is damaged".into()))
            }
        })
    }
}

fn blocking<T>(f: impl FnOnce() -> T) -> T {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(f)
        }
        _ => f(),
    }
}

struct ReadPool {
    idle: Mutex<Vec<Connection>>,
    ready: Condvar,
}

impl ReadPool {
    fn open(path: &Path) -> AppResult<Self> {
        let mut idle = Vec::with_capacity(SQLITE_READERS);
        for _ in 0..SQLITE_READERS {
            idle.push(db::open_reader(path)?);
        }
        Ok(Self {
            idle: Mutex::new(idle),
            ready: Condvar::new(),
        })
    }

    fn acquire(&self) -> AppResult<ReadGuard<'_>> {
        let mut idle = self.idle.lock().map_err(|_| pool_damaged())?;
        while idle.is_empty() {
            idle = self.ready.wait(idle).map_err(|_| pool_damaged())?;
        }
        let conn = idle.pop().ok_or_else(pool_damaged)?;
        Ok(ReadGuard {
            pool: self,
            conn: Some(conn),
        })
    }

    fn pause(&self) -> AppResult<PauseGuard<'_>> {
        let mut idle = self.idle.lock().map_err(|_| pool_damaged())?;
        let mut connections = Vec::with_capacity(SQLITE_READERS);
        loop {
            while let Some(conn) = idle.pop() {
                connections.push(conn);
            }
            if connections.len() == SQLITE_READERS {
                break;
            }
            idle = self.ready.wait(idle).map_err(|_| pool_damaged())?;
        }
        Ok(PauseGuard {
            pool: self,
            connections,
        })
    }
}

fn pool_damaged() -> ApiError {
    ApiError::Internal("database reader pool is damaged".into())
}

struct ReadGuard<'a> {
    pool: &'a ReadPool,
    conn: Option<Connection>,
}

impl ReadGuard<'_> {
    fn connection(&self) -> AppResult<&Connection> {
        self.conn.as_ref().ok_or_else(pool_damaged)
    }
}

impl Drop for ReadGuard<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            if let Ok(mut idle) = self.pool.idle.lock() {
                idle.push(conn);
                self.pool.ready.notify_one();
            }
        }
    }
}

struct PauseGuard<'a> {
    pool: &'a ReadPool,
    connections: Vec<Connection>,
}

impl Drop for PauseGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut idle) = self.pool.idle.lock() {
            for conn in self.connections.drain(..) {
                idle.push(conn);
            }
            self.pool.ready.notify_all();
        }
    }
}

pub(crate) fn sqlite_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("koreograf.db")
}

fn lock(conn: &Mutex<Connection>) -> AppResult<std::sync::MutexGuard<'_, Connection>> {
    conn.lock()
        .map_err(|_| ApiError::Internal("database lock is damaged".into()))
}

fn encrypted_secrets_in_sqlite(conn: &Connection) -> AppResult<bool> {
    let creds: i64 = conn.query_row(credentials::store::HAS_SECRET_BLOB, [], |row| row.get(0))?;
    if creds > 0 {
        return Ok(true);
    }
    let settings: i64 = conn.query_row(
        crate::features::operations::store::HAS_ENCRYPTED_SETTING,
        [],
        |row| row.get(0),
    )?;
    Ok(settings > 0)
}

impl Backend for SqliteBackend {
    fn engine(&self) -> &'static str {
        "sqlite"
    }

    fn try_schedule_lock(&self) -> AppResult<Option<ScheduleLease>> {
        Ok(Some(ScheduleLease { _connection: None }))
    }

    fn sqlite(&self) -> Option<&Mutex<Connection>> {
        Some(&self.conn)
    }

    fn export_sqlite(&self, dest: &Path) -> AppResult<()> {
        blocking(|| {
            let live = lock(&self.conn)?;
            let mut snapshot = Connection::open(dest)?;
            crate::features::operations::copy_database(&live, &mut snapshot)
        })
    }

    fn restore_sqlite(&self, source: &Path) -> AppResult<()> {
        blocking(|| {
            let mut live = lock(&self.conn)?;
            let paused = match &self.readers {
                Some(pool) => Some(pool.pause()?),
                None => None,
            };
            let source = Connection::open(source)?;
            crate::features::operations::copy_database(&source, &mut live)?;
            let result = db::ensure_schema(&live);
            drop(paused);
            result
        })
    }

    fn busy(&self) -> AppResult<bool> {
        self.with_read(crate::features::operations::busy)
    }

    fn pending_jobs(&self) -> AppResult<i64> {
        self.with_read(crate::features::operations::pending_jobs)
    }

    fn team_jobs_busy(&self, team_id: &str) -> AppResult<bool> {
        self.with_read(|live| crate::features::operations::team_jobs_busy(live, team_id))
    }

    fn ping(&self) -> AppResult<()> {
        self.with_read(|conn| {
            conn.query_row(store::sql::PING, [], |_| Ok(()))?;
            Ok(())
        })
    }

    fn has_encrypted_secrets(&self) -> AppResult<bool> {
        self.with_read(encrypted_secrets_in_sqlite)
    }

    fn settings_rows(&self) -> AppResult<HashMap<String, String>> {
        self.with_read(crate::features::operations::store::read_rows)
    }

    fn set_setting(&self, key: &str, value: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            crate::features::operations::store::set_setting(&conn, key, value)
        })
    }

    fn count_teams(&self) -> AppResult<i64> {
        self.with_read(identity_store::count_teams)
    }

    fn seed_state(&self, key: &str) -> AppResult<Option<String>> {
        self.with_read(|conn| crate::features::operations::store::seed_state(conn, key))
    }

    fn set_seed_state(&self, key: &str, value: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            crate::features::operations::store::set_seed_state(&conn, key, value)
        })
    }

    fn user_by_username(&self, username: &str) -> AppResult<Option<User>> {
        self.with_read(|conn| identity_store::user_by_username(conn, username))
    }

    fn user_by_session(&self, token: &str) -> AppResult<Option<User>> {
        let token_hash = crate::crypto::hash_session_token(token);
        let Some(found) =
            self.with_read(|conn| identity_store::session_lookup(conn, &token_hash))?
        else {
            return Ok(None);
        };
        let now = db::now();
        if found.expires_at < now {
            self.try_with_write(|conn| identity_store::delete_session(conn, &token_hash))?;
            return Ok(None);
        }
        if db::session_touch_due(found.last_seen_at.as_deref(), &now) {
            self.try_with_write(|conn| {
                identity_store::touch_session(conn, &found.session_id, &now)
            })?;
        }
        Ok(Some(found.user))
    }

    fn user_by_api_token(&self, token_hash: &str) -> AppResult<Option<User>> {
        let Some(found) =
            self.with_read(|conn| identity_store::api_token_lookup(conn, token_hash))?
        else {
            return Ok(None);
        };
        if db::has_expired(found.expires_at.as_deref()) {
            return Err(ApiError::TokenExpired);
        }
        let now = db::now();
        if db::token_touch_due(found.last_used_at.as_deref(), &now) {
            self.try_with_write(|conn| {
                identity_store::touch_api_token(conn, &found.token_id, &now)
            })?;
        }
        Ok(Some(found.user))
    }

    fn user_by_api_token_peek(&self, token_hash: &str) -> AppResult<Option<User>> {
        let Some(found) =
            self.with_read(|conn| identity_store::api_token_lookup(conn, token_hash))?
        else {
            return Ok(None);
        };
        if db::has_expired(found.expires_at.as_deref()) {
            return Err(ApiError::TokenExpired);
        }
        Ok(Some(found.user))
    }

    fn api_token_read_only(&self, token_hash: &str) -> AppResult<bool> {
        self.with_read(|conn| identity_store::api_token_read_only(conn, token_hash))
    }

    fn create_session(
        &self,
        token: &str,
        user_id: &str,
        user_agent: Option<&str>,
        source: Option<&str>,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::create_session(
                &conn,
                &crate::crypto::hash_session_token(token),
                user_id,
                user_agent,
                source,
            )
        })
    }

    fn delete_session(&self, token: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::delete_session(&conn, &crate::crypto::hash_session_token(token))
        })
    }

    fn purge_sessions(&self) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::purge_sessions(&conn)
        })
    }

    fn session_id(&self, token: &str) -> AppResult<Option<String>> {
        self.with_read(|conn| {
            identity_store::session_id(conn, &crate::crypto::hash_session_token(token))
        })
    }

    fn list_sessions(&self, user_id: &str) -> AppResult<Vec<Session>> {
        self.with_read(|conn| identity_store::list_sessions(conn, user_id))
    }

    fn revoke_session(&self, id: &str, user_id: &str) -> AppResult<bool> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::revoke_session(&conn, id, user_id)
        })
    }

    fn insert_user(
        &self,
        id: &str,
        username: &str,
        display_name: &str,
        password_hash: Option<&str>,
        auth_source: &str,
        is_admin: bool,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::insert_user(
                &conn,
                id,
                username,
                display_name,
                password_hash,
                auth_source,
                is_admin,
            )
        })
    }

    fn user_by_id(&self, id: &str) -> AppResult<Option<User>> {
        self.with_read(|conn| identity_store::user_by_id(conn, id))
    }

    fn list_users(&self) -> AppResult<Vec<(User, i64)>> {
        self.with_read(identity_store::list_users)
    }

    fn insert_service_account(
        &self,
        id: &str,
        username: &str,
        display_name: &str,
        created_by: &str,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::insert_service_account(&conn, id, username, display_name, created_by)
        })
    }

    fn service_account_by_id(&self, id: &str) -> AppResult<Option<ServiceAccount>> {
        self.with_read(|conn| identity_store::service_account_by_id(conn, id))
    }

    fn list_service_accounts(&self, user_id: &str, admin: bool) -> AppResult<Vec<ServiceAccount>> {
        self.with_read(|conn| identity_store::list_service_accounts(conn, user_id, admin))
    }

    fn update_profile(
        &self,
        id: &str,
        display_name: &str,
        email: Option<&str>,
        password_hash: Option<&str>,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::update_profile(&conn, id, display_name, email, password_hash)
        })
    }

    fn set_password_hash(
        &self,
        id: &str,
        expected_hash: &str,
        password_hash: &str,
    ) -> AppResult<bool> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::set_password_hash(&conn, id, expected_hash, password_hash)
        })
    }

    fn set_user_email(&self, id: &str, email: Option<&str>) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::set_user_email(&conn, id, email)
        })
    }

    fn update_user(
        &self,
        id: &str,
        display_name: &str,
        is_admin: bool,
        disabled: bool,
        password_hash: Option<&str>,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::update_user(&conn, id, display_name, is_admin, disabled, password_hash)
        })
    }

    fn update_user_guarded(
        &self,
        id: &str,
        display_name: &str,
        is_admin: bool,
        disabled: bool,
        password_hash: Option<&str>,
    ) -> AppResult<bool> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::update_user_guarded(
                &conn,
                id,
                display_name,
                is_admin,
                disabled,
                password_hash,
            )
        })
    }

    fn delete_user_sessions(&self, user_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::delete_user_sessions(&conn, user_id)
        })
    }

    fn delete_other_user_sessions(&self, user_id: &str, keep_session_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::delete_other_user_sessions(&conn, user_id, keep_session_id)
        })
    }

    fn delete_user(&self, id: &str) -> AppResult<bool> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::delete_user(&conn, id)
        })
    }

    fn delete_user_guarded(&self, id: &str) -> AppResult<bool> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::delete_user_guarded(&conn, id)
        })
    }

    fn create_api_token(
        &self,
        id: &str,
        user_id: &str,
        name: &str,
        prefix: &str,
        token_hash: &str,
        times: &ApiTokenTimes,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::create_api_token(&conn, id, user_id, name, prefix, token_hash, times)
        })
    }

    fn list_api_tokens(&self, user_id: &str) -> AppResult<Vec<ApiToken>> {
        self.with_read(|conn| identity_store::list_api_tokens(conn, user_id))
    }

    fn delete_api_token(&self, id: &str, user_id: &str) -> AppResult<bool> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::delete_api_token(&conn, id, user_id)
        })
    }

    fn list_teams_for_user(&self, user_id: &str, admin: bool) -> AppResult<Vec<(Team, String)>> {
        self.with_read(|conn| identity_store::list_teams_for_user(conn, user_id, admin))
    }

    fn list_user_memberships(&self, user_id: &str) -> AppResult<Vec<UserMembership>> {
        self.with_read(|conn| identity_store::list_user_memberships(conn, user_id))
    }

    fn replace_settings(&self, rows: &[(String, String)]) -> AppResult<()> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            crate::features::operations::store::replace(&mut conn, rows)
        })
    }

    fn environment(&self, id: &str) -> AppResult<Option<Environment>> {
        self.with_read(|conn| store::environments::environment(conn, id))
    }

    fn global_environments(&self) -> AppResult<Vec<Environment>> {
        self.with_read(store::environments::global_environments)
    }

    fn team_by_id(&self, id: &str) -> AppResult<Option<Team>> {
        self.with_read(|conn| identity_store::team_by_id(conn, id))
    }

    fn role_of(&self, team_id: &str, user_id: &str) -> AppResult<Option<String>> {
        self.with_read(|conn| identity_store::role_of(conn, team_id, user_id))
    }

    fn insert_team(
        &self,
        id: &str,
        organization_id: &str,
        name: &str,
        description: &str,
        ldap_group: Option<&str>,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::insert_team(&conn, id, organization_id, name, description, ldap_group)
        })
    }

    fn update_team(
        &self,
        id: &str,
        name: &str,
        description: &str,
        ldap_group: Option<&str>,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::update_team(&conn, id, name, description, ldap_group)
        })
    }

    fn set_team_organization(&self, team_id: &str, organization_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::set_team_organization(&conn, team_id, organization_id)
        })
    }

    fn insert_organization(&self, id: &str, name: &str, description: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::insert_organization(&conn, id, name, description)
        })
    }

    fn update_organization(&self, id: &str, name: &str, description: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::update_organization(&conn, id, name, description)
        })
    }

    fn organization(&self, id: &str) -> AppResult<Option<Organization>> {
        self.with_read(|conn| identity_store::organization(conn, id))
    }

    fn organization_by_name(&self, name: &str) -> AppResult<Option<Organization>> {
        self.with_read(|conn| identity_store::organization_by_name(conn, name))
    }

    fn list_organizations(&self, user_id: &str, admin: bool) -> AppResult<Vec<Organization>> {
        self.with_read(|conn| identity_store::list_organizations(conn, user_id, admin))
    }

    fn teams_in_organization(&self, organization_id: &str) -> AppResult<Vec<Team>> {
        self.with_read(|conn| identity_store::teams_in_organization(conn, organization_id))
    }

    fn teams_with_ldap(&self) -> AppResult<Vec<Team>> {
        self.with_read(identity_store::teams_with_ldap)
    }

    fn upsert_membership(
        &self,
        team_id: &str,
        user_id: &str,
        role: &str,
        source: &str,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::upsert_membership(&conn, team_id, user_id, role, source)
        })
    }

    fn grant_manual_membership(&self, team_id: &str, user_id: &str, role: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::grant_manual_membership(&conn, team_id, user_id, role)
        })
    }

    fn list_members(&self, team_id: &str) -> AppResult<Vec<Member>> {
        self.with_read(|conn| identity_store::list_members(conn, team_id))
    }

    fn delete_membership(&self, team_id: &str, user_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::delete_membership(&conn, team_id, user_id)
        })
    }

    fn delete_ldap_membership(&self, team_id: &str, user_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            identity_store::delete_ldap_membership(&conn, team_id, user_id)
        })
    }

    fn list_projects(&self, team_id: &str) -> AppResult<Vec<Project>> {
        self.with_read(|conn| projects::store::list_projects(conn, team_id))
    }

    fn project(&self, id: &str) -> AppResult<Option<Project>> {
        self.with_read(|conn| projects::store::project(conn, id))
    }

    fn project_visible(&self, id: &str, team_id: &str) -> AppResult<bool> {
        self.with_read(|conn| projects::store::project_visible(conn, id, team_id))
    }

    fn insert_project(&self, project: &Project) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::insert_project(&conn, project)
        })
    }

    fn delete_project(&self, id: &str, team_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::delete_project(&conn, id, team_id)
        })
    }

    fn set_project_details(
        &self,
        id: &str,
        name: &str,
        source_type: &str,
        source: &str,
        revision: &str,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::set_project_details(&conn, id, name, source_type, source, revision)
        })
    }

    fn set_project_organization(&self, id: &str, organization_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::set_project_organization(&conn, id, organization_id)
        })
    }

    fn replace_project_teams(&self, project_id: &str, team_ids: &[String]) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::replace_project_teams(&conn, project_id, team_ids)
        })
    }

    fn set_project_credential(&self, id: &str, credential_id: Option<&str>) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::set_project_credential(&conn, id, credential_id)
        })
    }

    fn set_project_admin_saved(&self, id: &str, admin_saved: bool) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::set_project_admin_saved(&conn, id, admin_saved)
        })
    }

    fn set_project_sync_success(
        &self,
        id: &str,
        at: &str,
        commit: &str,
        by: &str,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::set_project_sync_success(&conn, id, at, commit, by)
        })
    }

    fn set_project_sync_failed(&self, id: &str, by: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::set_project_sync_failed(&conn, id, by)
        })
    }

    fn list_inventories(&self, team_id: &str) -> AppResult<Vec<Inventory>> {
        self.with_read(|conn| inventories::store::list_inventories(conn, team_id))
    }

    fn count_inventories(&self, team_id: &str) -> AppResult<i64> {
        self.with_read(|conn| inventories::store::count_inventories(conn, team_id))
    }

    fn failed_inventory_syncs(&self, team_id: &str) -> AppResult<Vec<InventorySync>> {
        self.with_read(|conn| inventories::store::failed_inventory_syncs(conn, team_id))
    }

    fn inventory(&self, id: &str) -> AppResult<Option<Inventory>> {
        self.with_read(|conn| inventories::store::inventory(conn, id))
    }

    fn insert_inventory(
        &self,
        item: &Inventory,
        sources: &[InventorySource],
        refresh: bool,
    ) -> AppResult<()> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            let tx = conn.transaction()?;
            inventories::store::insert_inventory(&tx, item)?;
            for source in sources {
                inventories::store::insert_inventory_source(&tx, source)?;
            }
            if refresh {
                inventories::store::refresh_inventory_summary(&tx, &item.id)?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    fn update_inventory(&self, id: &str, team_id: &str, name: &str, body: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            inventories::store::update_inventory(&conn, id, team_id, name, body)
        })
    }

    fn set_inventory_admin_saved(&self, id: &str, admin_saved: bool) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            inventories::store::set_inventory_admin_saved(&conn, id, admin_saved)
        })
    }

    fn set_inventory_body(&self, id: &str, team_id: &str, body: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            inventories::store::set_inventory_body(&conn, id, team_id, body)
        })
    }

    fn list_inventory_sources(&self, inventory_id: &str) -> AppResult<Vec<InventorySource>> {
        self.with_read(|conn| inventories::store::list_inventory_sources(conn, inventory_id))
    }

    fn inventory_source(&self, id: &str) -> AppResult<Option<InventorySource>> {
        self.with_read(|conn| inventories::store::inventory_source(conn, id))
    }

    fn add_inventory_source(
        &self,
        inventory_id: &str,
        source: &InventorySource,
        admin_saved: bool,
    ) -> AppResult<()> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            let tx = conn.transaction()?;
            inventories::store::insert_inventory_source(&tx, source)?;
            inventories::store::refresh_inventory_summary(&tx, inventory_id)?;
            inventories::store::set_inventory_admin_saved(&tx, inventory_id, admin_saved)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn set_inventory_source_body(&self, id: &str, body: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            inventories::store::set_inventory_source_body(&conn, id, body)
        })
    }

    fn update_inventory_source(
        &self,
        source: &InventorySource,
        admin_saved: bool,
    ) -> AppResult<()> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            let tx = conn.transaction()?;
            inventories::store::update_inventory_source(
                &tx,
                &source.id,
                &source.name,
                &source.source_json,
                source.credential_id.as_deref(),
                &source.body,
                &source.vars_json,
            )?;
            inventories::store::refresh_inventory_summary(&tx, &source.inventory_id)?;
            inventories::store::set_inventory_admin_saved(&tx, &source.inventory_id, admin_saved)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn delete_inventory_source(
        &self,
        id: &str,
        inventory_id: &str,
        admin_saved: bool,
    ) -> AppResult<()> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            let tx = conn.transaction()?;
            inventories::store::delete_inventory_source(&tx, id, inventory_id)?;
            inventories::store::refresh_inventory_summary(&tx, inventory_id)?;
            inventories::store::set_inventory_admin_saved(&tx, inventory_id, admin_saved)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn refresh_inventory_summary(&self, inventory_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            inventories::store::refresh_inventory_summary(&conn, inventory_id)
        })
    }

    fn constructed_inputs(&self, inventory_id: &str) -> AppResult<Vec<String>> {
        self.with_read(|conn| inventories::store::constructed_inputs(conn, inventory_id))
    }

    fn set_constructed_inputs(&self, inventory_id: &str, input_ids: &[String]) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            inventories::store::set_constructed_inputs(&conn, inventory_id, input_ids)
        })
    }

    fn constructed_using_inventory(
        &self,
        inventory_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<String>> {
        self.with_read(|conn| {
            inventories::store::constructed_using_inventory(conn, inventory_id, team_id)
        })
    }

    fn sync_inventory_sources(
        &self,
        inventory_id: &str,
        bodies: &[(String, String, String)],
        admin_saved: bool,
        at: &str,
        by: &str,
    ) -> AppResult<()> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            let tx = conn.transaction()?;
            for (source_id, body, vars_json) in bodies {
                inventories::store::set_inventory_source_body(&tx, source_id, body)?;
                inventories::store::set_inventory_source_vars(&tx, source_id, vars_json)?;
            }
            inventories::store::refresh_inventory_summary(&tx, inventory_id)?;
            inventories::store::set_inventory_admin_saved(&tx, inventory_id, admin_saved)?;
            inventories::store::set_inventory_sync_success(&tx, inventory_id, at, by)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn set_inventory_sync_failed(&self, inventory_id: &str, by: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            inventories::store::set_inventory_sync_failed(&conn, inventory_id, by)
        })
    }

    fn delete_inventory(&self, id: &str, team_id: &str) -> AppResult<()> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            inventories::store::delete_inventory(&mut conn, id, team_id)
        })
    }

    fn templates_using_inventory(
        &self,
        inventory_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<String>> {
        self.with_read(|conn| {
            inventories::store::templates_using_inventory(conn, inventory_id, team_id)
        })
    }

    fn workflows_using_inventory(
        &self,
        inventory_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<String>> {
        self.with_read(|conn| {
            inventories::store::workflows_using_inventory(conn, inventory_id, team_id)
        })
    }

    fn workflows_using_template(&self, template_id: &str, team_id: &str) -> AppResult<Vec<String>> {
        self.with_read(|conn| projects::store::workflows_using_template(conn, template_id, team_id))
    }

    fn workflows_using_credential(
        &self,
        credential_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<String>> {
        self.with_read(|conn| {
            projects::store::workflows_using_credential(conn, credential_id, team_id)
        })
    }

    fn hooks_using_template(&self, template_id: &str, team_id: &str) -> AppResult<Vec<String>> {
        self.with_read(|conn| store::hooks::hooks_using_template(conn, template_id, team_id))
    }

    fn hooks_using_workflow(&self, workflow_id: &str, team_id: &str) -> AppResult<Vec<String>> {
        self.with_read(|conn| store::hooks::hooks_using_workflow(conn, workflow_id, team_id))
    }

    fn list_credentials(&self, team_id: &str) -> AppResult<Vec<Credential>> {
        self.with_read(|conn| credentials::store::list_credentials(conn, team_id))
    }

    fn list_credential_secrets(&self, team_id: &str) -> AppResult<Vec<Credential>> {
        self.with_read(|conn| credentials::store::list_credential_secrets(conn, team_id))
    }

    fn credential(&self, id: &str) -> AppResult<Option<Credential>> {
        self.with_read(|conn| credentials::store::credential(conn, id))
    }

    fn insert_credential(&self, item: &Credential) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            credentials::store::insert_credential(&conn, item)
        })
    }

    fn update_credential(&self, item: &Credential) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            credentials::store::update_credential(&conn, item)
        })
    }

    fn delete_credential(&self, id: &str, team_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            credentials::store::delete_credential(&conn, id, team_id)
        })
    }

    fn credential_usages(
        &self,
        credential_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<CredentialUsage>> {
        self.with_read(|conn| credentials::store::credential_usages(conn, credential_id, team_id))
    }

    fn list_environments(&self, team_id: &str) -> AppResult<Vec<Environment>> {
        self.with_read(|conn| {
            let team = identity_store::team_by_id(conn, team_id)?.ok_or(ApiError::NotFound)?;
            store::environments::list_environments(conn, &team)
        })
    }

    fn insert_environment(&self, item: &Environment) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            store::environments::insert_environment(&conn, item)
        })
    }

    fn update_environment(&self, item: &Environment) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            store::environments::update_environment(&conn, item)
        })
    }

    fn delete_environment(&self, id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            store::environments::delete_environment(&conn, id)
        })
    }

    fn list_templates(&self, team_id: &str) -> AppResult<Vec<Template>> {
        self.with_read(|conn| projects::store::list_templates(conn, team_id))
    }

    fn template(&self, id: &str) -> AppResult<Option<Template>> {
        self.with_read(|conn| projects::store::template(conn, id))
    }

    fn insert_template(&self, item: &Template, credential_ids: &[String]) -> AppResult<()> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            let tx = conn.transaction()?;
            projects::store::insert_template(&tx, item)?;
            projects::store::save_template_credentials(&tx, &item.id, credential_ids)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn update_template(&self, item: &Template, credential_ids: &[String]) -> AppResult<()> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            let tx = conn.transaction()?;
            projects::store::update_template(&tx, item)?;
            projects::store::save_template_credentials(&tx, &item.id, credential_ids)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn delete_template(&self, id: &str, team_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::delete_template(&conn, id, team_id)
        })
    }

    fn template_credential_ids(&self, template_id: &str) -> AppResult<Vec<String>> {
        self.with_read(|conn| projects::store::template_credential_ids(conn, template_id))
    }

    fn list_template_credential_links(&self, team_id: &str) -> AppResult<Vec<(String, String)>> {
        self.with_read(|conn| projects::store::list_template_credential_links(conn, team_id))
    }

    fn list_template_groups(&self, team_id: &str) -> AppResult<Vec<TemplateGroup>> {
        self.with_read(|conn| projects::store::list_template_groups(conn, team_id))
    }

    fn template_group(&self, id: &str) -> AppResult<Option<TemplateGroup>> {
        self.with_read(|conn| projects::store::template_group(conn, id))
    }

    fn insert_template_group(&self, item: &TemplateGroup) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::insert_template_group(&conn, item)
        })
    }

    fn update_template_group(&self, item: &TemplateGroup) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::update_template_group(&conn, item)
        })
    }

    fn delete_template_group(&self, id: &str, team_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            projects::store::delete_template_group(&conn, id, team_id)
        })
    }

    fn replace_template_groups(
        &self,
        team_id: &str,
        items: &[TemplateGroupDraft],
    ) -> AppResult<Vec<TemplateGroup>> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            let tx = conn.transaction()?;
            let groups = projects::store::replace_template_groups(&tx, team_id, items)?;
            tx.commit()?;
            Ok(groups)
        })
    }

    fn list_hooks(&self, team_id: &str) -> AppResult<Vec<Hook>> {
        self.with_read(|conn| store::hooks::list_hooks(conn, team_id))
    }

    fn hook(&self, id: &str) -> AppResult<Option<Hook>> {
        self.with_read(|conn| store::hooks::hook(conn, id))
    }

    fn insert_hook(&self, item: &Hook) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            store::hooks::insert_hook(&conn, item)
        })
    }

    fn update_hook(&self, item: &Hook) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            store::hooks::update_hook(&conn, item)
        })
    }

    fn delete_hook(&self, id: &str, team_id: &str) -> AppResult<()> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            store::hooks::delete_hook(&mut conn, id, team_id)
        })
    }

    fn list_deliveries(&self, team_id: &str, limit: i64) -> AppResult<Vec<Delivery>> {
        self.with_read(|conn| store::deliveries::list_deliveries(conn, team_id, limit))
    }

    fn insert_delivery(&self, item: &NewDelivery<'_>) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            store::deliveries::insert_delivery(&conn, *item)
        })
    }

    fn prune_hook_deliveries(&self, cutoff: &str, keep: i64, limit: i64) -> AppResult<usize> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            store::deliveries::prune_hook_deliveries(&mut conn, cutoff, keep, limit)
        })
    }

    fn list_mail_deliveries(&self, team_id: &str, limit: i64) -> AppResult<Vec<MailDelivery>> {
        self.with_read(|conn| {
            crate::features::mail::store::list_mail_deliveries(conn, team_id, limit)
        })
    }

    fn insert_mail_delivery(&self, item: &NewMailDelivery<'_>) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            crate::features::mail::store::insert_mail_delivery(&conn, item)
        })
    }

    fn prune_mail_deliveries(&self, cutoff: &str, keep: i64, limit: i64) -> AppResult<usize> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            crate::features::mail::store::prune_mail_deliveries(&mut conn, cutoff, keep, limit)
        })
    }

    fn insert_activity(&self, item: &Activity) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            activity::store::insert_activity(&conn, item)
        })
    }

    fn list_activity(
        &self,
        team_id: &str,
        query: &ActivityQuery,
    ) -> AppResult<(Vec<Activity>, i64)> {
        self.with_read(|conn| activity::store::list_activity(conn, team_id, query))
    }

    fn prune_activity(&self, team_id: &str, keep: i64) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            activity::store::prune_activity(&conn, team_id, keep)
        })
    }

    fn job(&self, id: &str) -> AppResult<Option<Job>> {
        self.with_read(|conn| jobs::store::job(conn, id))
    }

    fn open_jobs_for_workflow_run(&self, workflow_job_id: &str) -> AppResult<Vec<String>> {
        self.with_read(|conn| jobs::store::open_jobs_for_workflow_run(conn, workflow_job_id))
    }

    fn open_jobs_for_workflow(&self, workflow_id: &str, team_id: &str) -> AppResult<Vec<String>> {
        self.with_read(|conn| jobs::store::open_jobs_for_workflow(conn, workflow_id, team_id))
    }

    fn list_jobs(&self, team_id: &str, query: &JobQuery) -> AppResult<(Vec<Job>, i64)> {
        self.with_read(|conn| jobs::store::list_jobs(conn, team_id, query))
    }

    fn glance_jobs(
        &self,
        team_id: &str,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<jobs::store::GlanceJobs> {
        self.with_read(|conn| jobs::store::glance_jobs(conn, team_id, cutoff, limit))
    }

    fn glance_hosts(
        &self,
        team_id: &str,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<jobs::store::GlanceHosts> {
        self.with_read(|conn| jobs::store::glance_hosts(conn, team_id, cutoff, limit))
    }

    fn insert_job(&self, item: &Job) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            jobs::store::insert_job(&conn, item)
        })
    }

    fn mark_running(&self, id: &str) -> AppResult<bool> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            jobs::store::mark_running(&conn, id)
        })
    }

    fn set_failed_hosts(&self, id: &str, failed_hosts: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            jobs::store::set_failed_hosts(&conn, id, failed_hosts)
        })
    }

    fn set_job_parameters(&self, id: &str, parameters: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            jobs::store::set_job_parameters(&conn, id, parameters)
        })
    }

    fn finish_job(&self, id: &str, status: &str) -> AppResult<bool> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            jobs::store::finish_job(&conn, id, status)
        })
    }

    fn prune_job_logs(&self, cutoff: &str, limit: i64) -> AppResult<jobs::store::PrunedJobLogs> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            jobs::store::prune_job_logs(&mut conn, cutoff, limit)
        })
    }

    fn prune_workflow_runs(
        &self,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<workflows::store::PrunedWorkflowRuns> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            workflows::store::prune_workflow_runs(&mut conn, cutoff, limit)
        })
    }

    fn reconcile_interrupted(&self, line: &str) -> AppResult<jobs::store::Interrupted> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            jobs::store::reconcile_interrupted(&mut conn, line)
        })
    }

    fn insert_event(&self, job_id: &str, stream: &str, line: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            jobs::store::insert_event(&conn, job_id, stream, line)
        })
    }

    fn insert_events(&self, job_id: &str, events: &[jobs::store::NewEvent<'_>]) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            jobs::store::insert_events(&conn, job_id, events)
        })
    }

    fn events_after(&self, job_id: &str, after: i64, limit: i64) -> AppResult<Vec<JobEvent>> {
        self.with_read(|conn| jobs::store::events_after(conn, job_id, after, limit))
    }

    fn events_all_after(&self, job_id: &str, after: i64, limit: i64) -> AppResult<Vec<JobEvent>> {
        self.with_read(|conn| jobs::store::events_all_after(conn, job_id, after, limit))
    }

    fn ansible_events_after(
        &self,
        job_id: &str,
        after: i64,
        limit: i64,
    ) -> AppResult<Vec<JobEvent>> {
        self.with_read(|conn| jobs::store::ansible_events_after(conn, job_id, after, limit))
    }

    fn tofu_events_after(&self, job_id: &str, after: i64, limit: i64) -> AppResult<Vec<JobEvent>> {
        self.with_read(|conn| jobs::store::tofu_events_after(conn, job_id, after, limit))
    }

    fn events_count_between(&self, job_id: &str, after: i64, before: i64) -> AppResult<i64> {
        self.with_read(|conn| jobs::store::events_count_between(conn, job_id, after, before))
    }

    fn events_bytes(&self, job_id: &str) -> AppResult<i64> {
        self.with_read(|conn| jobs::store::events_bytes(conn, job_id))
    }

    fn events_last(&self, job_id: &str, limit: i64) -> AppResult<Vec<JobEvent>> {
        self.with_read(|conn| jobs::store::events_last(conn, job_id, limit))
    }

    fn insert_host_results(
        &self,
        job_id: &str,
        team_id: &str,
        inventory_id: Option<&str>,
        runs: &[db::HostRun],
        at: &str,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            jobs::store::insert_host_results(&conn, job_id, team_id, inventory_id, runs, at)
        })
    }

    fn host_history(
        &self,
        team_id: &str,
        inventory_id: &str,
        host: &str,
        limit: i64,
        offset: i64,
    ) -> AppResult<(Vec<db::HostHistoryEntry>, i64)> {
        self.with_read(|conn| {
            jobs::store::host_history(conn, team_id, inventory_id, host, limit, offset)
        })
    }

    fn workflow_job(&self, id: &str) -> AppResult<Option<WorkflowJob>> {
        self.with_read(|conn| workflows::store::workflow_job(conn, id))
    }

    fn list_workflow_jobs(
        &self,
        team_id: &str,
        workflow_id: &str,
        limit: i64,
    ) -> AppResult<Vec<WorkflowJob>> {
        self.with_read(|conn| {
            workflows::store::list_workflow_jobs(conn, team_id, workflow_id, limit)
        })
    }

    fn active_workflow_runs(&self, workflow_id: &str, team_id: &str) -> AppResult<Vec<String>> {
        self.with_read(|conn| workflows::store::active_workflow_runs(conn, workflow_id, team_id))
    }

    fn glance_workflow_runs(
        &self,
        team_id: &str,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<workflows::store::GlanceWorkflowRuns> {
        self.with_read(|conn| workflows::store::glance_workflow_runs(conn, team_id, cutoff, limit))
    }

    fn insert_workflow_job(&self, item: &WorkflowJob) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            workflows::store::insert_workflow_job(&conn, item)
        })
    }

    fn set_workflow_status(&self, id: &str, status: &str, finish: bool) -> AppResult<bool> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            workflows::store::set_workflow_status(&conn, id, status, finish)
        })
    }

    fn insert_workflow_node(&self, workflow_job_id: &str, node_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            workflows::store::insert_workflow_node(&conn, workflow_job_id, node_id)
        })
    }

    fn set_workflow_node(
        &self,
        workflow_job_id: &str,
        node_id: &str,
        phase: &str,
        job_id: Option<&str>,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            workflows::store::set_workflow_node(&conn, workflow_job_id, node_id, phase, job_id)
        })
    }

    fn workflow_nodes(&self, workflow_job_id: &str) -> AppResult<Vec<WorkflowNodeRow>> {
        self.with_read(|conn| workflows::store::workflow_nodes(conn, workflow_job_id))
    }

    fn recent_jobs(&self, team_id: &str, limit: i64) -> AppResult<Vec<Job>> {
        self.with_read(|conn| jobs::store::recent_jobs(conn, team_id, limit))
    }

    fn recent_launched_templates(
        &self,
        team_id: &str,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<Vec<jobs::store::LaunchedTemplate>> {
        self.with_read(|conn| jobs::store::recent_launched_templates(conn, team_id, cutoff, limit))
    }

    fn dashboard_activity(
        &self,
        team_id: &str,
        from: &str,
        to: &str,
        buckets: &[String],
    ) -> AppResult<jobs::store::DashboardActivity> {
        self.with_read(|conn| jobs::store::dashboard_activity(conn, team_id, from, to, buckets))
    }

    fn import_report(&self) -> AppResult<Option<serde_json::Value>> {
        self.with_read(crate::features::operations::report)
    }

    fn first_workflow(&self, team_id: &str) -> AppResult<Option<Workflow>> {
        self.with_read(|conn| workflows::store::first_workflow(conn, team_id))
    }

    fn first_hook(&self, team_id: &str) -> AppResult<Option<Hook>> {
        self.with_read(|conn| store::hooks::first_hook(conn, team_id))
    }

    fn list_workflows(&self, team_id: &str) -> AppResult<Vec<Workflow>> {
        self.with_read(|conn| workflows::store::list_workflows(conn, team_id))
    }

    fn workflow(&self, id: &str) -> AppResult<Option<Workflow>> {
        self.with_read(|conn| workflows::store::workflow(conn, id))
    }

    fn insert_workflow(&self, item: &Workflow) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            workflows::store::insert_workflow(&conn, item)
        })
    }

    fn update_workflow(&self, item: &Workflow, expected_version: Option<i64>) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            workflows::store::update_workflow(&conn, item, expected_version)
        })
    }

    fn delete_workflow(&self, id: &str, team_id: &str) -> AppResult<()> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            workflows::store::delete_workflow(&mut conn, id, team_id)
        })
    }

    fn workflow_team(&self, id: &str) -> AppResult<Option<String>> {
        self.with_read(|conn| Ok(workflows::store::workflow(conn, id)?.map(|item| item.team_id)))
    }

    fn list_team_schedules(&self, team_id: &str) -> AppResult<Vec<(Schedule, String)>> {
        self.with_read(|conn| schedules::store::list_team_schedules(conn, team_id))
    }

    fn schedule(&self, id: &str) -> AppResult<Option<Schedule>> {
        self.with_read(|conn| schedules::store::schedule(conn, id))
    }

    fn list_schedules(&self, kind: &str, target_id: &str) -> AppResult<Vec<Schedule>> {
        self.with_read(|conn| schedules::store::list_schedules(conn, kind, target_id))
    }

    fn insert_schedule(&self, item: &Schedule) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            schedules::store::insert_schedule(&conn, item)
        })
    }

    fn update_schedule(&self, item: &Schedule) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            schedules::store::update_schedule(&conn, item)
        })
    }

    fn delete_schedule(&self, id: &str, team_id: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            schedules::store::delete_schedule(&conn, id, team_id)
        })
    }

    fn set_schedule_enabled(
        &self,
        id: &str,
        team_id: &str,
        enabled: bool,
        next_run_at: Option<&str>,
        occurrence_count: i64,
    ) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            schedules::store::set_schedule_enabled(
                &conn,
                id,
                team_id,
                enabled,
                next_run_at,
                occurrence_count,
            )
        })
    }

    fn claim_missed(&self, id: &str, team_id: &str) -> AppResult<Option<String>> {
        blocking(|| {
            let mut conn = lock(&self.conn)?;
            schedules::store::claim_missed(&mut conn, id, team_id)
        })
    }

    fn restore_missed(&self, id: &str, team_id: &str, missed_at: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            schedules::store::restore_missed(&conn, id, team_id, missed_at)
        })
    }

    fn due_schedules(&self, now: &str) -> AppResult<Vec<Schedule>> {
        self.with_read(|conn| schedules::store::due_schedules(conn, now))
    }

    fn claim_schedule(&self, id: &str, expected_next_run_at: &str) -> AppResult<bool> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            schedules::store::claim_schedule(&conn, id, expected_next_run_at)
        })
    }

    fn release_schedule_claim(&self, id: &str, expected_next_run_at: &str) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            schedules::store::release_schedule_claim(&conn, id, expected_next_run_at)
        })
    }

    fn clear_schedule_claims(&self) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            schedules::store::clear_schedule_claims(&conn)
        })
    }

    fn finish_schedule_claim(
        &self,
        id: &str,
        expected_next_run_at: &str,
        next_run_at: Option<&str>,
        occurrence_count: i64,
    ) -> AppResult<bool> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            schedules::store::finish_schedule_claim(
                &conn,
                id,
                expected_next_run_at,
                next_run_at,
                occurrence_count,
            )
        })
    }

    fn advance_schedule(
        &self,
        id: &str,
        expected_next_run_at: &str,
        next_run_at: Option<&str>,
        occurrence_count: i64,
    ) -> AppResult<bool> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            schedules::store::advance_schedule(
                &conn,
                id,
                expected_next_run_at,
                next_run_at,
                occurrence_count,
            )
        })
    }

    fn note_miss(&self, id: &str, missed_at: Option<&str>) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            schedules::store::note_miss(&conn, id, missed_at)
        })
    }

    fn set_launch_block(&self, id: &str, reason: Option<&str>) -> AppResult<()> {
        blocking(|| {
            let conn = lock(&self.conn)?;
            schedules::store::set_launch_block(&conn, id, reason)
        })
    }
}

pub(crate) struct PostgresBackend {
    pool: Pool,
    config: PostgresConfig,
}

impl PostgresBackend {
    pub(crate) fn open(config: &PostgresConfig) -> anyhow::Result<Self> {
        let backend = Self {
            pool: build_pool(config)?,
            config: config.clone(),
        };
        backend.ensure_schema()?;
        Ok(backend)
    }

    fn run<F, T>(&self, future: F) -> AppResult<T>
    where
        F: std::future::Future<Output = AppResult<T>>,
    {
        let handle = tokio::runtime::Handle::try_current().map_err(|_| {
            ApiError::Internal("The PostgreSQL backend needs a Tokio runtime.".to_string())
        })?;
        if handle.runtime_flavor() != tokio::runtime::RuntimeFlavor::MultiThread {
            return Err(ApiError::Internal(
                "The PostgreSQL backend needs a multi-thread Tokio runtime.".to_string(),
            ));
        }
        tokio::task::block_in_place(|| handle.block_on(future))
    }

    fn with_client<T, F, Fut>(&self, body: F) -> AppResult<T>
    where
        F: FnOnce(PgClient) -> Fut,
        Fut: std::future::Future<Output = AppResult<T>>,
    {
        self.run(async {
            let client = self.pool.get().await.map_err(pool_error)?;
            body(PgClient(client)).await
        })
    }

    fn ensure_schema(&self) -> AppResult<()> {
        self.with_client(|client| async move { db::ensure_postgres_schema(&client).await })
    }
}

fn build_pool(config: &PostgresConfig) -> anyhow::Result<Pool> {
    let manager = match config.sslmode {
        SslMode::Disable => Manager::from_config(
            postgres_config(config),
            tokio_postgres::NoTls,
            ManagerConfig::default(),
        ),
        _ => Manager::from_config(
            postgres_config(config),
            tls_connector(config)?,
            ManagerConfig::default(),
        ),
    };
    Pool::builder(manager)
        .max_size(config.pool_size())
        .build()
        .map_err(|err| anyhow::anyhow!("The PostgreSQL connection pool cannot start: {err}"))
}

fn pool_error(err: deadpool_postgres::PoolError) -> ApiError {
    match err {
        deadpool_postgres::PoolError::Backend(err) => err.into(),
        other => ApiError::Internal(format!(
            "The PostgreSQL connection pool is unavailable: {other}"
        )),
    }
}

async fn postgres_search_jobs(
    client: &PgClient,
    team_id: &str,
    query: &JobQuery,
) -> AppResult<(Vec<Job>, i64)> {
    let dialect = store::sql::Dialect::Postgres;
    let ids_sql = jobs::store::search_job_ids_sql(dialect, team_id, query);
    let ids_params = ids_sql.postgres_params();
    let rows = client
        .query(&store::sql::postgres(&ids_sql.sql), &ids_params)
        .await?;
    let ids = rows
        .iter()
        .map(|row| row.try_get::<_, String>(0))
        .collect::<Result<Vec<_>, _>>()?;
    let (page_ids, total) = jobs::store::search_page(&ids, query);
    if page_ids.is_empty() {
        return Ok((Vec::new(), total));
    }
    let page = jobs::store::jobs_by_ids_sql(&page_ids);
    let page_params = page.postgres_params();
    let rows = client
        .query(&store::sql::postgres(&page.sql), &page_params)
        .await?;
    let items = rows
        .iter()
        .map(jobs::store::row_job)
        .collect::<AppResult<Vec<_>>>()?;
    Ok((items, total))
}

fn postgres_config(config: &PostgresConfig) -> tokio_postgres::Config {
    let mut pg = tokio_postgres::Config::new();
    pg.host(&config.host)
        .port(config.port)
        .dbname(&config.database)
        .user(&config.user)
        .application_name("koreograf")
        .connect_timeout(Duration::from_secs(config.connect_timeout_secs))
        .ssl_mode(match config.sslmode {
            SslMode::Disable => tokio_postgres::config::SslMode::Disable,
            SslMode::Prefer => tokio_postgres::config::SslMode::Prefer,
            SslMode::Require | SslMode::VerifyCa | SslMode::VerifyFull => {
                tokio_postgres::config::SslMode::Require
            }
        });
    if !config.password().is_empty() {
        pg.password(config.password());
    }
    pg
}

pub(crate) async fn connect_client(config: &PostgresConfig) -> anyhow::Result<Client> {
    let pg = postgres_config(config);
    let target = config.target();
    match config.sslmode {
        SslMode::Disable => {
            let (client, connection) = pg
                .connect(tokio_postgres::NoTls)
                .await
                .map_err(|err| connection_error(err, &target))?;
            tokio::spawn(async move {
                if let Err(err) = connection.await {
                    tracing::error!(error = %err, "PostgreSQL connection ended");
                }
            });
            Ok(client)
        }
        _ => {
            let tls = tls_connector(config)?;
            let (client, connection) = pg
                .connect(tls)
                .await
                .map_err(|err| connection_error(err, &target))?;
            tokio::spawn(async move {
                if let Err(err) = connection.await {
                    tracing::error!(error = %err, "PostgreSQL connection ended");
                }
            });
            Ok(client)
        }
    }
}

fn tls_connector(
    config: &PostgresConfig,
) -> anyhow::Result<tokio_postgres_rustls::MakeRustlsConnect> {
    let mut roots = rustls::RootCertStore::empty();
    if let Some(path) = &config.ca_file {
        let certs = rustls::pki_types::CertificateDer::pem_file_iter(path)
            .map_err(|_| anyhow::anyhow!("KOREOGRAF_DATABASE_CA_FILE cannot be read."))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| anyhow::anyhow!("KOREOGRAF_DATABASE_CA_FILE is not valid PEM."))?;
        if certs.is_empty() {
            return Err(anyhow::anyhow!(
                "KOREOGRAF_DATABASE_CA_FILE holds no certificate."
            ));
        }
        for cert in certs {
            roots
                .add(cert)
                .map_err(|_| anyhow::anyhow!("KOREOGRAF_DATABASE_CA_FILE is not valid PEM."))?;
        }
    } else {
        let native = rustls_native_certs::load_native_certs();
        for cert in native.certs {
            roots.add(cert).ok();
        }
    }
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let client = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .map_err(|err| anyhow::anyhow!("The PostgreSQL TLS client cannot start: {err}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(tokio_postgres_rustls::MakeRustlsConnect::new(client))
}

fn connection_error(err: tokio_postgres::Error, target: &str) -> anyhow::Error {
    if let Some(db) = err.as_db_error() {
        let message = match db.code().code() {
            "28P01" | "28000" => {
                format!("PostgreSQL at {target} rejected the database user or password.")
            }
            "3D000" => format!("PostgreSQL at {target} has no database with that name."),
            "42501" => format!("PostgreSQL at {target} denied the required rights to the user."),
            _ => format!(
                "PostgreSQL at {target} refused the connection: {}",
                db.message()
            ),
        };
        return anyhow::anyhow!(message);
    }
    anyhow::anyhow!(
        "PostgreSQL at {target} is unreachable: {:#}",
        anyhow::Error::new(err)
    )
}

fn pg_count(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

impl Backend for PostgresBackend {
    fn engine(&self) -> &'static str {
        "postgresql"
    }

    fn try_schedule_lock(&self) -> AppResult<Option<ScheduleLease>> {
        let config = self.config.clone();
        self.run(async move {
            let client = connect_client(&config)
                .await
                .map_err(|err| ApiError::Internal(err.to_string()))?;
            let held: bool = client
                .query_one("SELECT pg_try_advisory_lock($1)", &[&SCHEDULE_LOCK_KEY])
                .await?
                .get(0);
            Ok(held.then(|| ScheduleLease {
                _connection: Some(client),
            }))
        })
    }

    fn sqlite(&self) -> Option<&Mutex<Connection>> {
        None
    }

    fn export_sqlite(&self, dest: &Path) -> AppResult<()> {
        self.with_client(|client| async move { crate::portable::to_sqlite(&client, dest).await })
    }

    fn restore_sqlite(&self, source: &Path) -> AppResult<()> {
        self.with_client(|client| async move {
            client.batch_execute("BEGIN").await?;
            let result = async {
                client
                    .batch_execute("ALTER TABLE users DISABLE TRIGGER users_keep_an_admin")
                    .await?;
                crate::portable::copy_from_sqlite(&client, source, true).await?;
                client
                    .batch_execute("ALTER TABLE users ENABLE TRIGGER users_keep_an_admin")
                    .await?;
                Ok::<(), ApiError>(())
            }
            .await;
            match result {
                Ok(()) => {
                    client.batch_execute("COMMIT").await?;
                    Ok(())
                }
                Err(err) => {
                    let _ = client.batch_execute("ROLLBACK").await;
                    Err(err)
                }
            }
        })
    }

    fn busy(&self) -> AppResult<bool> {
        self.with_client(|client| async move {
            let jobs: i64 = client
                .query_one(&store::sql::postgres(jobs::store::JOBS_BUSY), &[])
                .await?
                .get(0);
            let flows: i64 = client
                .query_one(
                    &store::sql::postgres(workflows::store::WORKFLOW_JOBS_BUSY),
                    &[],
                )
                .await?
                .get(0);
            Ok(jobs > 0 || flows > 0)
        })
    }

    fn pending_jobs(&self) -> AppResult<i64> {
        self.with_client(|client| async move {
            let row = client
                .query_one(
                    &store::sql::postgres(jobs::store::JOBS_BY_STATUS),
                    &[&jobs::store::PENDING],
                )
                .await?;
            Ok(row.get(0))
        })
    }

    fn team_jobs_busy(&self, team_id: &str) -> AppResult<bool> {
        self.with_client(|client| async move {
            let row = client
                .query_one(
                    &store::sql::postgres(jobs::store::TEAM_JOBS_BUSY),
                    &[&team_id],
                )
                .await?;
            let count: i64 = row.get(0);
            Ok(count > 0)
        })
    }

    fn ping(&self) -> AppResult<()> {
        self.with_client(|client| async move {
            client.query_one(store::sql::PING, &[]).await?;
            Ok(())
        })
    }

    fn has_encrypted_secrets(&self) -> AppResult<bool> {
        self.with_client(|client| async move {
            let creds = client
                .query_one(
                    &store::sql::postgres(credentials::store::HAS_SECRET_BLOB),
                    &[],
                )
                .await?;
            let cred_count: i64 = creds.get(0);
            if cred_count > 0 {
                return Ok(true);
            }
            let settings = client
                .query_one(
                    &store::sql::postgres(
                        crate::features::operations::store::HAS_ENCRYPTED_SETTING,
                    ),
                    &[],
                )
                .await?;
            let setting_count: i64 = settings.get(0);
            Ok(setting_count > 0)
        })
    }

    fn settings_rows(&self) -> AppResult<HashMap<String, String>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(crate::features::operations::store::SETTINGS_ROWS),
                    &[],
                )
                .await?;
            Ok(rows
                .into_iter()
                .map(|row| (row.get(0), row.get(1)))
                .collect())
        })
    }

    fn set_setting(&self, key: &str, value: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(crate::features::operations::store::INSERT_SETTING),
                    &[&key, &value],
                )
                .await?;
            Ok(())
        })
    }

    fn count_teams(&self) -> AppResult<i64> {
        self.with_client(|client| async move {
            let row = client
                .query_one(&store::sql::postgres(identity_store::COUNT_TEAMS), &[])
                .await?;
            Ok(row.get(0))
        })
    }

    fn seed_state(&self, key: &str) -> AppResult<Option<String>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(crate::features::operations::store::SEED_STATE),
                    &[&key],
                )
                .await?;
            Ok(row.map(|row| row.get(0)))
        })
    }

    fn set_seed_state(&self, key: &str, value: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(crate::features::operations::store::SET_SEED_STATE),
                    &[&key, &value],
                )
                .await?;
            Ok(())
        })
    }

    fn user_by_username(&self, username: &str) -> AppResult<Option<User>> {
        self.with_client(|client| async move {
            let sql = store::sql::Dialect::Postgres.render(&identity_store::user_by_username_sql(
                store::sql::Dialect::Postgres,
            ));
            let row = client.query_opt(&sql, &[&username]).await?;
            row.as_ref().map(identity_store::row_user).transpose()
        })
    }

    fn user_by_session(&self, token: &str) -> AppResult<Option<User>> {
        let token_hash = crate::crypto::hash_session_token(token);
        let row = self.with_client(|client| async move {
            client
                .query_opt(
                    &store::sql::postgres(identity_store::USER_BY_SESSION),
                    &[&token_hash],
                )
                .await
                .map_err(ApiError::from)
        })?;
        let Some(row) = row else {
            return Ok(None);
        };
        let expires: String = row.try_get(9)?;
        let session_id: String = row.try_get(10)?;
        let last_seen_at: Option<String> = row.try_get(11)?;
        let now = db::now();
        if expires < now {
            self.delete_session(token)?;
            return Ok(None);
        }
        if db::session_touch_due(last_seen_at.as_deref(), &now) {
            self.with_client(|client| async move {
                client
                    .execute(
                        &store::sql::postgres(identity_store::TOUCH_SESSION),
                        &[&session_id, &now],
                    )
                    .await
                    .map_err(ApiError::from)
            })?;
        }
        Ok(Some(identity_store::row_user(&row)?))
    }

    fn user_by_api_token(&self, token_hash: &str) -> AppResult<Option<User>> {
        let row = self.with_client(|client| async move {
            client
                .query_opt(
                    &store::sql::postgres(identity_store::USER_BY_API_TOKEN),
                    &[&token_hash],
                )
                .await
                .map_err(ApiError::from)
        })?;
        let Some(row) = row else {
            return Ok(None);
        };
        let token_id: String = row.try_get(9)?;
        let expires_at: Option<String> = row.try_get(10)?;
        let last_used_at: Option<String> = row.try_get(11)?;
        if db::has_expired(expires_at.as_deref()) {
            return Err(ApiError::TokenExpired);
        }
        let now = db::now();
        if db::token_touch_due(last_used_at.as_deref(), &now) {
            self.with_client(|client| async move {
                client
                    .execute(
                        &store::sql::postgres(identity_store::TOUCH_API_TOKEN),
                        &[&token_id, &now],
                    )
                    .await
                    .map_err(ApiError::from)
            })?;
        }
        Ok(Some(identity_store::row_user(&row)?))
    }

    fn user_by_api_token_peek(&self, token_hash: &str) -> AppResult<Option<User>> {
        let row = self.with_client(|client| async move {
            client
                .query_opt(
                    &store::sql::postgres(identity_store::USER_BY_API_TOKEN),
                    &[&token_hash],
                )
                .await
                .map_err(ApiError::from)
        })?;
        let Some(row) = row else {
            return Ok(None);
        };
        let expires_at: Option<String> = row.try_get(10)?;
        if db::has_expired(expires_at.as_deref()) {
            return Err(ApiError::TokenExpired);
        }
        Ok(Some(identity_store::row_user(&row)?))
    }

    fn api_token_read_only(&self, token_hash: &str) -> AppResult<bool> {
        let row = self.with_client(|client| async move {
            client
                .query_opt(
                    &store::sql::postgres(identity_store::API_TOKEN_READ_ONLY),
                    &[&token_hash],
                )
                .await
                .map_err(ApiError::from)
        })?;
        let Some(row) = row else {
            return Ok(false);
        };
        let scope: String = row.try_get(0)?;
        let expires_at: Option<String> = row.try_get(1)?;
        let disabled: i32 = row.try_get(2)?;
        Ok(scope == "read" && disabled == 0 && !db::has_expired(expires_at.as_deref()))
    }

    fn create_session(
        &self,
        token: &str,
        user_id: &str,
        user_agent: Option<&str>,
        source: Option<&str>,
    ) -> AppResult<()> {
        let times = db::session_times();
        let token = crate::crypto::hash_session_token(token);
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::CREATE_SESSION),
                    &[
                        &token,
                        &times.id,
                        &user_id,
                        &times.created_at,
                        &times.last_seen_at,
                        &times.expires_at,
                        &user_agent,
                        &source,
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn delete_session(&self, token: &str) -> AppResult<()> {
        let token = crate::crypto::hash_session_token(token);
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::DELETE_SESSION),
                    &[&token],
                )
                .await?;
            Ok(())
        })
    }

    fn purge_sessions(&self) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::PURGE_SESSIONS),
                    &[&db::now()],
                )
                .await?;
            Ok(())
        })
    }

    fn session_id(&self, token: &str) -> AppResult<Option<String>> {
        let token = crate::crypto::hash_session_token(token);
        self.with_client(|client| async move {
            let row = client
                .query_opt(&store::sql::postgres(identity_store::SESSION_ID), &[&token])
                .await?;
            Ok(row.map(|row| row.get(0)))
        })
    }

    fn list_sessions(&self, user_id: &str) -> AppResult<Vec<Session>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(identity_store::LIST_SESSIONS),
                    &[&user_id, &db::now()],
                )
                .await?;
            rows.iter()
                .map(identity_store::row_session)
                .collect::<AppResult<Vec<_>>>()
        })
    }

    fn revoke_session(&self, id: &str, user_id: &str) -> AppResult<bool> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(identity_store::DELETE_SESSION_FOR_USER),
                    &[&id, &user_id],
                )
                .await?;
            Ok(changed > 0)
        })
    }

    fn insert_user(
        &self,
        id: &str,
        username: &str,
        display_name: &str,
        password_hash: Option<&str>,
        auth_source: &str,
        is_admin: bool,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::INSERT_USER),
                    &[
                        &id,
                        &username,
                        &display_name,
                        &password_hash,
                        &auth_source,
                        &(is_admin as i32),
                        &db::now(),
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn user_by_id(&self, id: &str) -> AppResult<Option<User>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(&store::sql::postgres(identity_store::USER_BY_ID), &[&id])
                .await?;
            row.as_ref().map(identity_store::row_user).transpose()
        })
    }

    fn list_users(&self) -> AppResult<Vec<(User, i64)>> {
        self.with_client(|client| async move {
            let sql = store::sql::Dialect::Postgres.render(&identity_store::list_users_sql(
                store::sql::Dialect::Postgres,
            ));
            let rows = client.query(&sql, &[]).await?;
            rows.iter()
                .map(|row| Ok((identity_store::row_user(row)?, row.try_get::<_, i64>(9)?)))
                .collect()
        })
    }

    fn insert_service_account(
        &self,
        id: &str,
        username: &str,
        display_name: &str,
        created_by: &str,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::INSERT_SERVICE_ACCOUNT),
                    &[&id, &username, &display_name, &db::now(), &created_by],
                )
                .await?;
            Ok(())
        })
    }

    fn service_account_by_id(&self, id: &str) -> AppResult<Option<ServiceAccount>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(identity_store::SERVICE_ACCOUNT_BY_ID),
                    &[&id],
                )
                .await?;
            row.as_ref()
                .map(identity_store::row_service_account)
                .transpose()
        })
    }

    fn list_service_accounts(&self, user_id: &str, admin: bool) -> AppResult<Vec<ServiceAccount>> {
        let sql =
            store::sql::Dialect::Postgres.render(&identity_store::list_service_accounts_sql(admin));
        self.with_client(|client| async move {
            let rows = if admin {
                client.query(&sql, &[]).await?
            } else {
                client.query(&sql, &[&user_id]).await?
            };
            rows.iter()
                .map(identity_store::row_service_account)
                .collect()
        })
    }

    fn update_profile(
        &self,
        id: &str,
        display_name: &str,
        email: Option<&str>,
        password_hash: Option<&str>,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            if let Some(password_hash) = password_hash {
                client
                    .execute(
                        &store::sql::postgres(identity_store::UPDATE_PROFILE_PASSWORD),
                        &[&id, &display_name, &email, &password_hash],
                    )
                    .await?;
            } else {
                client
                    .execute(
                        &store::sql::postgres(identity_store::UPDATE_PROFILE),
                        &[&id, &display_name, &email],
                    )
                    .await?;
            }
            Ok(())
        })
    }

    fn set_password_hash(
        &self,
        id: &str,
        expected_hash: &str,
        password_hash: &str,
    ) -> AppResult<bool> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(identity_store::UPDATE_PASSWORD_HASH),
                    &[&id, &password_hash, &expected_hash],
                )
                .await?;
            Ok(changed > 0)
        })
    }

    fn set_user_email(&self, id: &str, email: Option<&str>) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::SET_USER_EMAIL),
                    &[&id, &email],
                )
                .await?;
            Ok(())
        })
    }

    fn update_user(
        &self,
        id: &str,
        display_name: &str,
        is_admin: bool,
        disabled: bool,
        password_hash: Option<&str>,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            if let Some(password_hash) = password_hash {
                client
                    .execute(
                        &store::sql::postgres(identity_store::UPDATE_USER_PASSWORD),
                        &[
                            &id,
                            &display_name,
                            &(is_admin as i32),
                            &(disabled as i32),
                            &password_hash,
                        ],
                    )
                    .await?;
            } else {
                client
                    .execute(
                        &store::sql::postgres(identity_store::UPDATE_USER),
                        &[&id, &display_name, &(is_admin as i32), &(disabled as i32)],
                    )
                    .await?;
            }
            Ok(())
        })
    }

    fn update_user_guarded(
        &self,
        id: &str,
        display_name: &str,
        is_admin: bool,
        disabled: bool,
        password_hash: Option<&str>,
    ) -> AppResult<bool> {
        self.with_client(|client| async move {
            client.batch_execute("BEGIN").await?;
            let changed = async {
                client
                    .query(
                        &store::sql::postgres(identity_store::LOCK_ACTIVE_ADMINS),
                        &[],
                    )
                    .await?;
                let changed = if let Some(password_hash) = password_hash {
                    client
                        .execute(
                            &store::sql::postgres(identity_store::UPDATE_USER_PASSWORD_GUARDED),
                            &[
                                &id,
                                &display_name,
                                &(is_admin as i32),
                                &(disabled as i32),
                                &password_hash,
                            ],
                        )
                        .await?
                } else {
                    client
                        .execute(
                            &store::sql::postgres(identity_store::UPDATE_USER_GUARDED),
                            &[&id, &display_name, &(is_admin as i32), &(disabled as i32)],
                        )
                        .await?
                };
                Ok::<u64, ApiError>(changed)
            }
            .await;
            match changed {
                Ok(changed) => match client.batch_execute("COMMIT").await {
                    Ok(()) => Ok(changed > 0),
                    Err(err) => {
                        let _ = client.batch_execute("ROLLBACK").await;
                        Err(err.into())
                    }
                },
                Err(err) => {
                    let _ = client.batch_execute("ROLLBACK").await;
                    Err(err)
                }
            }
        })
    }

    fn delete_user_sessions(&self, user_id: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::DELETE_USER_SESSIONS),
                    &[&user_id],
                )
                .await?;
            Ok(())
        })
    }

    fn delete_other_user_sessions(&self, user_id: &str, keep_session_id: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::DELETE_OTHER_USER_SESSIONS),
                    &[&user_id, &keep_session_id],
                )
                .await?;
            Ok(())
        })
    }

    fn delete_user(&self, id: &str) -> AppResult<bool> {
        self.with_client(|client| async move {
            Ok(client
                .execute(&store::sql::postgres(identity_store::DELETE_USER), &[&id])
                .await?
                > 0)
        })
    }

    fn delete_user_guarded(&self, id: &str) -> AppResult<bool> {
        self.with_client(|client| async move {
            client.batch_execute("BEGIN").await?;
            let changed = async {
                client
                    .query(
                        &store::sql::postgres(identity_store::LOCK_ACTIVE_ADMINS),
                        &[],
                    )
                    .await?;
                let changed = client
                    .execute(
                        &store::sql::postgres(identity_store::DELETE_USER_GUARDED),
                        &[&id],
                    )
                    .await?;
                Ok::<u64, ApiError>(changed)
            }
            .await;
            match changed {
                Ok(changed) => match client.batch_execute("COMMIT").await {
                    Ok(()) => Ok(changed > 0),
                    Err(err) => {
                        let _ = client.batch_execute("ROLLBACK").await;
                        Err(err.into())
                    }
                },
                Err(err) => {
                    let _ = client.batch_execute("ROLLBACK").await;
                    Err(err)
                }
            }
        })
    }

    fn create_api_token(
        &self,
        id: &str,
        user_id: &str,
        name: &str,
        prefix: &str,
        token_hash: &str,
        times: &ApiTokenTimes,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::CREATE_API_TOKEN),
                    &[
                        &id,
                        &user_id,
                        &name,
                        &prefix,
                        &token_hash,
                        &times.created_at,
                        &times.expires_at,
                        &times.scope,
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn list_api_tokens(&self, user_id: &str) -> AppResult<Vec<ApiToken>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(identity_store::LIST_API_TOKENS),
                    &[&user_id],
                )
                .await?;
            rows.iter().map(identity_store::row_api_token).collect()
        })
    }

    fn delete_api_token(&self, id: &str, user_id: &str) -> AppResult<bool> {
        self.with_client(|client| async move {
            Ok(client
                .execute(
                    &store::sql::postgres(identity_store::DELETE_API_TOKEN),
                    &[&id, &user_id],
                )
                .await?
                > 0)
        })
    }

    fn list_teams_for_user(&self, user_id: &str, admin: bool) -> AppResult<Vec<(Team, String)>> {
        let sql = store::sql::postgres(&identity_store::teams_for_user_sql(admin));
        self.with_client(|client| async move {
            let rows = client.query(&sql, &[&user_id]).await?;
            rows.iter()
                .map(|row| Ok((identity_store::row_team(row)?, row.try_get::<_, String>(7)?)))
                .collect()
        })
    }

    fn list_user_memberships(&self, user_id: &str) -> AppResult<Vec<UserMembership>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(identity_store::MEMBERSHIPS_FOR_USER),
                    &[&user_id],
                )
                .await?;
            rows.iter()
                .map(identity_store::row_user_membership)
                .collect()
        })
    }

    fn replace_settings(&self, rows: &[(String, String)]) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            transaction
                .execute(
                    &store::sql::postgres(crate::features::operations::store::DELETE_SETTINGS),
                    &[],
                )
                .await?;
            for (key, value) in rows {
                transaction
                    .execute(
                        &store::sql::postgres(crate::features::operations::store::INSERT_SETTING),
                        &[key, value],
                    )
                    .await?;
            }
            transaction.commit().await?;
            Ok(())
        })
    }

    fn environment(&self, id: &str) -> AppResult<Option<Environment>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(store::environments::ENVIRONMENT_BY_ID),
                    &[&id],
                )
                .await?;
            row.as_ref()
                .map(store::environments::row_environment)
                .transpose()
        })
    }

    fn global_environments(&self) -> AppResult<Vec<Environment>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(store::environments::GLOBAL_ENVIRONMENTS),
                    &[],
                )
                .await?;
            rows.iter()
                .map(store::environments::row_environment)
                .collect()
        })
    }

    fn team_by_id(&self, id: &str) -> AppResult<Option<Team>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(&store::sql::postgres(identity_store::TEAM_BY_ID), &[&id])
                .await?;
            row.as_ref().map(identity_store::row_team).transpose()
        })
    }

    fn role_of(&self, team_id: &str, user_id: &str) -> AppResult<Option<String>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(identity_store::ROLE_OF),
                    &[&team_id, &user_id],
                )
                .await?;
            Ok(row.map(|row| row.get(0)))
        })
    }

    fn insert_team(
        &self,
        id: &str,
        organization_id: &str,
        name: &str,
        description: &str,
        ldap_group: Option<&str>,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::INSERT_TEAM),
                    &[
                        &id,
                        &organization_id,
                        &name,
                        &description,
                        &ldap_group,
                        &db::now(),
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn update_team(
        &self,
        id: &str,
        name: &str,
        description: &str,
        ldap_group: Option<&str>,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(identity_store::UPDATE_TEAM),
                    &[&id, &name, &description, &ldap_group],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn set_team_organization(&self, team_id: &str, organization_id: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(identity_store::SET_TEAM_ORGANIZATION),
                    &[&team_id, &organization_id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn insert_organization(&self, id: &str, name: &str, description: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::INSERT_ORGANIZATION),
                    &[&id, &name, &description, &db::now()],
                )
                .await?;
            Ok(())
        })
    }

    fn update_organization(&self, id: &str, name: &str, description: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(identity_store::UPDATE_ORGANIZATION),
                    &[&id, &name, &description],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn organization(&self, id: &str) -> AppResult<Option<Organization>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(identity_store::ORGANIZATION_BY_ID),
                    &[&id],
                )
                .await?;
            row.as_ref()
                .map(identity_store::row_organization)
                .transpose()
        })
    }

    fn organization_by_name(&self, name: &str) -> AppResult<Option<Organization>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(identity_store::ORGANIZATION_BY_NAME),
                    &[&name],
                )
                .await?;
            row.as_ref()
                .map(identity_store::row_organization)
                .transpose()
        })
    }

    fn list_organizations(&self, user_id: &str, admin: bool) -> AppResult<Vec<Organization>> {
        let sql = store::sql::postgres(if admin {
            identity_store::ORGANIZATIONS_ALL
        } else {
            identity_store::ORGANIZATIONS_FOR_USER
        });
        self.with_client(|client| async move {
            let rows = if admin {
                client.query(&sql, &[]).await?
            } else {
                client.query(&sql, &[&user_id]).await?
            };
            rows.iter().map(identity_store::row_organization).collect()
        })
    }

    fn teams_in_organization(&self, organization_id: &str) -> AppResult<Vec<Team>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(identity_store::TEAMS_IN_ORGANIZATION),
                    &[&organization_id],
                )
                .await?;
            rows.iter().map(identity_store::row_team).collect()
        })
    }

    fn teams_with_ldap(&self) -> AppResult<Vec<Team>> {
        self.with_client(|client| async move {
            let rows = client
                .query(&store::sql::postgres(identity_store::TEAMS_WITH_LDAP), &[])
                .await?;
            rows.iter().map(identity_store::row_team).collect()
        })
    }

    fn upsert_membership(
        &self,
        team_id: &str,
        user_id: &str,
        role: &str,
        source: &str,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::UPSERT_MEMBERSHIP),
                    &[&team_id, &user_id, &role, &source],
                )
                .await?;
            Ok(())
        })
    }

    fn grant_manual_membership(&self, team_id: &str, user_id: &str, role: &str) -> AppResult<()> {
        let source = self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(identity_store::MEMBERSHIP_SOURCE),
                    &[&team_id, &user_id],
                )
                .await?;
            Ok::<Option<String>, ApiError>(row.map(|row| row.get(0)))
        })?;
        if source.as_deref() == Some("ldap") {
            return Err(ApiError::bad(
                "the_membership_comes_from_ldap_or_active_directory",
            ));
        }
        self.upsert_membership(team_id, user_id, role, "manual")
    }

    fn list_members(&self, team_id: &str) -> AppResult<Vec<Member>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(identity_store::LIST_MEMBERS),
                    &[&team_id],
                )
                .await?;
            rows.iter().map(identity_store::row_member).collect()
        })
    }

    fn delete_membership(&self, team_id: &str, user_id: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::DELETE_MEMBERSHIP),
                    &[&team_id, &user_id],
                )
                .await?;
            Ok(())
        })
    }

    fn delete_ldap_membership(&self, team_id: &str, user_id: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(identity_store::DELETE_LDAP_MEMBERSHIP),
                    &[&team_id, &user_id],
                )
                .await?;
            Ok(())
        })
    }

    fn list_projects(&self, team_id: &str) -> AppResult<Vec<Project>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(projects::store::LIST_PROJECTS),
                    &[&team_id],
                )
                .await?;
            let mut projects = rows
                .iter()
                .map(projects::store::row_project)
                .collect::<AppResult<Vec<_>>>()?;
            for project in &mut projects {
                project.team_ids =
                    projects::store::postgres_project_team_ids(client.inner(), &project.id).await?;
            }
            Ok(projects)
        })
    }

    fn project(&self, id: &str) -> AppResult<Option<Project>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(projects::store::PROJECT_BY_ID),
                    &[&id],
                )
                .await?;
            let Some(row) = row else {
                return Ok(None);
            };
            let mut project = projects::store::row_project(&row)?;
            project.team_ids =
                projects::store::postgres_project_team_ids(client.inner(), &project.id).await?;
            Ok(Some(project))
        })
    }

    fn project_visible(&self, id: &str, team_id: &str) -> AppResult<bool> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(projects::store::PROJECT_VISIBLE),
                    &[&id, &team_id],
                )
                .await?;
            Ok(row.is_some())
        })
    }

    fn insert_project(&self, project: &Project) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            transaction
                .execute(
                    &store::sql::postgres(projects::store::INSERT_PROJECT),
                    &[
                        &project.id,
                        &project.team_id,
                        &project.organization_id,
                        &project.name,
                        &project.source_type,
                        &project.source,
                        &project.revision,
                        &project.credential_id,
                        &project.created_at,
                        &(project.admin_saved as i32),
                    ],
                )
                .await?;
            projects::store::postgres_write_project_teams(
                transaction.inner(),
                &project.id,
                &project.team_ids,
            )
            .await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn delete_project(&self, id: &str, team_id: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(projects::store::DELETE_PROJECT),
                    &[&id, &team_id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn set_project_details(
        &self,
        id: &str,
        name: &str,
        source_type: &str,
        source: &str,
        revision: &str,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(projects::store::SET_PROJECT_DETAILS),
                    &[&id, &name, &source_type, &source, &revision],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn set_project_organization(&self, id: &str, organization_id: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(projects::store::SET_PROJECT_ORGANIZATION),
                    &[&id, &organization_id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn replace_project_teams(&self, project_id: &str, team_ids: &[String]) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            projects::store::postgres_write_project_teams(
                transaction.inner(),
                project_id,
                team_ids,
            )
            .await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn set_project_credential(&self, id: &str, credential_id: Option<&str>) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(projects::store::SET_PROJECT_CREDENTIAL),
                    &[&id, &credential_id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn set_project_admin_saved(&self, id: &str, admin_saved: bool) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(projects::store::SET_PROJECT_ADMIN_SAVED),
                    &[&id, &(admin_saved as i32)],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn set_project_sync_success(
        &self,
        id: &str,
        at: &str,
        commit: &str,
        by: &str,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(projects::store::SET_PROJECT_SYNC_SUCCESS),
                    &[&id, &at, &commit, &by],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn set_project_sync_failed(&self, id: &str, by: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(projects::store::SET_PROJECT_SYNC_FAILED),
                    &[&id, &by],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn list_inventories(&self, team_id: &str) -> AppResult<Vec<Inventory>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(inventories::store::LIST_INVENTORIES),
                    &[&team_id],
                )
                .await?;
            rows.iter().map(inventories::store::row_inventory).collect()
        })
    }

    fn count_inventories(&self, team_id: &str) -> AppResult<i64> {
        self.with_client(|client| async move {
            let row = client
                .query_one(
                    &store::sql::postgres(inventories::store::COUNT_INVENTORIES),
                    &[&team_id],
                )
                .await?;
            Ok(row.get(0))
        })
    }

    fn failed_inventory_syncs(&self, team_id: &str) -> AppResult<Vec<InventorySync>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(inventories::store::FAILED_INVENTORY_SYNCS),
                    &[&team_id],
                )
                .await?;
            rows.iter()
                .map(inventories::store::row_inventory_sync)
                .collect()
        })
    }

    fn inventory(&self, id: &str) -> AppResult<Option<Inventory>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(inventories::store::INVENTORY_BY_ID),
                    &[&id],
                )
                .await?;
            row.as_ref()
                .map(inventories::store::row_inventory)
                .transpose()
        })
    }

    fn insert_inventory(
        &self,
        item: &Inventory,
        sources: &[InventorySource],
        refresh: bool,
    ) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            transaction
                .execute(
                    &store::sql::postgres(inventories::store::INSERT_INVENTORY),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.name,
                        &item.body,
                        &item.created_at,
                        &item.source_kind,
                        &item.source_json,
                        &item.credential_id,
                        &(item.admin_saved as i32),
                        &item.vars_json,
                    ],
                )
                .await?;
            for source in sources {
                inventories::store::postgres_insert_source(transaction.inner(), source).await?;
            }
            if refresh {
                inventories::store::postgres_refresh_summary(transaction.inner(), &item.id).await?;
            }
            transaction.commit().await?;
            Ok(())
        })
    }

    fn update_inventory(&self, id: &str, team_id: &str, name: &str, body: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(inventories::store::UPDATE_INVENTORY),
                    &[&id, &team_id, &name, &body],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn set_inventory_admin_saved(&self, id: &str, admin_saved: bool) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(inventories::store::SET_INVENTORY_ADMIN_SAVED),
                    &[&id, &(admin_saved as i32)],
                )
                .await?;
            Ok(())
        })
    }

    fn set_inventory_body(&self, id: &str, team_id: &str, body: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(inventories::store::SET_INVENTORY_BODY),
                    &[&id, &team_id, &body],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn list_inventory_sources(&self, inventory_id: &str) -> AppResult<Vec<InventorySource>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(inventories::store::LIST_SOURCES),
                    &[&inventory_id],
                )
                .await?;
            rows.iter()
                .map(inventories::store::row_inventory_source)
                .collect()
        })
    }

    fn inventory_source(&self, id: &str) -> AppResult<Option<InventorySource>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(inventories::store::SOURCE_BY_ID),
                    &[&id],
                )
                .await?;
            row.as_ref()
                .map(inventories::store::row_inventory_source)
                .transpose()
        })
    }

    fn add_inventory_source(
        &self,
        inventory_id: &str,
        source: &InventorySource,
        admin_saved: bool,
    ) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            inventories::store::postgres_insert_source(transaction.inner(), source).await?;
            inventories::store::postgres_refresh_summary(transaction.inner(), inventory_id).await?;
            transaction
                .execute(
                    &store::sql::postgres(inventories::store::SET_INVENTORY_ADMIN_SAVED),
                    &[&inventory_id, &(admin_saved as i32)],
                )
                .await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn set_inventory_source_body(&self, id: &str, body: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(inventories::store::SET_SOURCE_BODY),
                    &[&id, &body],
                )
                .await?;
            Ok(())
        })
    }

    fn update_inventory_source(
        &self,
        source: &InventorySource,
        admin_saved: bool,
    ) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            let changed = transaction
                .execute(
                    &store::sql::postgres(inventories::store::UPDATE_SOURCE),
                    &[
                        &source.id,
                        &source.name,
                        &source.source_json,
                        &source.credential_id,
                        &source.body,
                        &source.vars_json,
                    ],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            inventories::store::postgres_refresh_summary(transaction.inner(), &source.inventory_id)
                .await?;
            transaction
                .execute(
                    &store::sql::postgres(inventories::store::SET_INVENTORY_ADMIN_SAVED),
                    &[&source.inventory_id, &(admin_saved as i32)],
                )
                .await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn delete_inventory_source(
        &self,
        id: &str,
        inventory_id: &str,
        admin_saved: bool,
    ) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            let changed = transaction
                .execute(
                    &store::sql::postgres(inventories::store::DELETE_SOURCE),
                    &[&id, &inventory_id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            inventories::store::postgres_refresh_summary(transaction.inner(), inventory_id).await?;
            transaction
                .execute(
                    &store::sql::postgres(inventories::store::SET_INVENTORY_ADMIN_SAVED),
                    &[&inventory_id, &(admin_saved as i32)],
                )
                .await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn refresh_inventory_summary(&self, inventory_id: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            inventories::store::postgres_refresh_summary(client.inner(), inventory_id).await
        })
    }

    fn constructed_inputs(&self, inventory_id: &str) -> AppResult<Vec<String>> {
        self.with_client(|client| async move {
            inventories::store::postgres_constructed_inputs(client.inner(), inventory_id).await
        })
    }

    fn set_constructed_inputs(&self, inventory_id: &str, input_ids: &[String]) -> AppResult<()> {
        self.with_client(|client| async move {
            inventories::store::postgres_set_constructed_inputs(
                client.inner(),
                inventory_id,
                input_ids,
            )
            .await
        })
    }

    fn constructed_using_inventory(
        &self,
        inventory_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<String>> {
        self.with_client(|client| async move {
            inventories::store::postgres_constructed_using_inventory(
                client.inner(),
                inventory_id,
                team_id,
            )
            .await
        })
    }

    fn sync_inventory_sources(
        &self,
        inventory_id: &str,
        bodies: &[(String, String, String)],
        admin_saved: bool,
        at: &str,
        by: &str,
    ) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            for (source_id, body, vars_json) in bodies {
                transaction
                    .execute(
                        &store::sql::postgres(inventories::store::SET_SOURCE_BODY),
                        &[source_id, body],
                    )
                    .await?;
                transaction
                    .execute(
                        &store::sql::postgres(inventories::store::SET_SOURCE_VARS),
                        &[source_id, vars_json],
                    )
                    .await?;
            }
            inventories::store::postgres_refresh_summary(transaction.inner(), inventory_id).await?;
            transaction
                .execute(
                    &store::sql::postgres(inventories::store::SET_INVENTORY_ADMIN_SAVED),
                    &[&inventory_id, &(admin_saved as i32)],
                )
                .await?;
            transaction
                .execute(
                    &store::sql::postgres(inventories::store::SET_INVENTORY_SYNC_SUCCESS),
                    &[&inventory_id, &at, &by],
                )
                .await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn set_inventory_sync_failed(&self, inventory_id: &str, by: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(inventories::store::SET_INVENTORY_SYNC_FAILED),
                    &[&inventory_id, &by],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn delete_inventory(&self, id: &str, team_id: &str) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            let changed = transaction
                .execute(
                    &store::sql::postgres(inventories::store::DELETE_INVENTORY),
                    &[&id, &team_id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            transaction.commit().await?;
            Ok(())
        })
    }

    fn templates_using_inventory(
        &self,
        inventory_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<String>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(inventories::store::TEMPLATES_USING_INVENTORY),
                    &[&inventory_id, &team_id],
                )
                .await?;
            Ok(rows.iter().map(|row| row.get(0)).collect())
        })
    }

    fn workflows_using_inventory(
        &self,
        inventory_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<String>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(inventories::store::WORKFLOW_GRAPHS),
                    &[&team_id],
                )
                .await?;
            let mut names = Vec::new();
            for row in rows {
                let name: String = row.get(0);
                let graph: String = row.get(1);
                if inventories::store::workflow_references_inventory(&graph, inventory_id) {
                    names.push(name);
                }
            }
            Ok(names)
        })
    }

    fn workflows_using_template(&self, template_id: &str, team_id: &str) -> AppResult<Vec<String>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(projects::store::WORKFLOW_GRAPHS),
                    &[&team_id],
                )
                .await?;
            let mut names = Vec::new();
            for row in rows {
                let name: String = row.get(0);
                let graph: String = row.get(1);
                if projects::store::workflow_references_template(&graph, template_id) {
                    names.push(name);
                }
            }
            Ok(names)
        })
    }

    fn workflows_using_credential(
        &self,
        credential_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<String>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(projects::store::WORKFLOW_GRAPHS),
                    &[&team_id],
                )
                .await?;
            let mut names = Vec::new();
            for row in rows {
                let name: String = row.get(0);
                let graph: String = row.get(1);
                if projects::store::workflow_references_credential(&graph, credential_id) {
                    names.push(name);
                }
            }
            Ok(names)
        })
    }

    fn hooks_using_template(&self, template_id: &str, team_id: &str) -> AppResult<Vec<String>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(store::hooks::HOOKS_USING_TEMPLATE),
                    &[&template_id, &team_id],
                )
                .await?;
            Ok(rows.iter().map(|row| row.get(0)).collect())
        })
    }

    fn hooks_using_workflow(&self, workflow_id: &str, team_id: &str) -> AppResult<Vec<String>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(store::hooks::HOOKS_USING_WORKFLOW),
                    &[&workflow_id, &team_id],
                )
                .await?;
            Ok(rows.iter().map(|row| row.get(0)).collect())
        })
    }

    fn list_credentials(&self, team_id: &str) -> AppResult<Vec<Credential>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(credentials::store::LIST_CREDENTIALS),
                    &[&team_id],
                )
                .await?;
            rows.iter()
                .map(credentials::store::row_credential)
                .collect()
        })
    }

    fn list_credential_secrets(&self, team_id: &str) -> AppResult<Vec<Credential>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(credentials::store::LIST_CREDENTIAL_SECRETS),
                    &[&team_id],
                )
                .await?;
            rows.iter()
                .map(credentials::store::row_credential)
                .collect()
        })
    }

    fn credential(&self, id: &str) -> AppResult<Option<Credential>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(credentials::store::CREDENTIAL_BY_ID),
                    &[&id],
                )
                .await?;
            row.as_ref()
                .map(credentials::store::row_credential)
                .transpose()
        })
    }

    fn insert_credential(&self, item: &Credential) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(credentials::store::INSERT_CREDENTIAL),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.name,
                        &item.kind,
                        &item.secret_blob,
                        &item.created_at,
                        &(item.auto as i32),
                        &(item.disabled as i32),
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn update_credential(&self, item: &Credential) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(credentials::store::UPDATE_CREDENTIAL),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.name,
                        &item.secret_blob,
                        &(item.disabled as i32),
                    ],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn delete_credential(&self, id: &str, team_id: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(credentials::store::DELETE_CREDENTIAL),
                    &[&id, &team_id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn credential_usages(
        &self,
        credential_id: &str,
        team_id: &str,
    ) -> AppResult<Vec<CredentialUsage>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(credentials::store::CREDENTIAL_USAGES),
                    &[&credential_id, &team_id],
                )
                .await?;
            rows.iter()
                .map(credentials::store::row_credential_usage)
                .collect()
        })
    }

    fn list_environments(&self, team_id: &str) -> AppResult<Vec<Environment>> {
        let team = self.team_by_id(team_id)?.ok_or(ApiError::NotFound)?;
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(store::environments::LIST_ENVIRONMENTS),
                    &[&team.organization_id, &team.id],
                )
                .await?;
            rows.iter()
                .map(store::environments::row_environment)
                .collect()
        })
    }

    fn insert_environment(&self, item: &Environment) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(store::environments::INSERT_ENVIRONMENT),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.organization_id,
                        &item.name,
                        &item.tool,
                        &item.image,
                        &item.pull_policy,
                        &item.network,
                        &item.description,
                        &item.created_at,
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn update_environment(&self, item: &Environment) -> AppResult<()> {
        let global = item.team_id.is_none() && item.organization_id.is_none();
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            let changed = transaction
                .execute(
                    &store::sql::postgres(store::environments::UPDATE_ENVIRONMENT),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.organization_id,
                        &item.name,
                        &item.tool,
                        &item.image,
                        &item.pull_policy,
                        &item.network,
                        &item.description,
                    ],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            for key in crate::features::operations::DEFAULT_ENVIRONMENT_KEYS {
                let tool = key.trim_start_matches("default_environment_");
                if global && crate::runner::environment_fits_tool(tool, &item.tool) {
                    continue;
                }
                transaction
                    .execute(
                        &store::sql::postgres(store::environments::DELETE_DEFAULT_SETTING),
                        &[&key, &item.id],
                    )
                    .await?;
            }
            transaction.commit().await?;
            Ok(())
        })
    }

    fn delete_environment(&self, id: &str) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            let changed = transaction
                .execute(
                    &store::sql::postgres(store::environments::DELETE_ENVIRONMENT),
                    &[&id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            for key in crate::features::operations::DEFAULT_ENVIRONMENT_KEYS {
                transaction
                    .execute(
                        &store::sql::postgres(store::environments::DELETE_DEFAULT_SETTING),
                        &[&key, &id],
                    )
                    .await?;
            }
            transaction.commit().await?;
            Ok(())
        })
    }

    fn list_templates(&self, team_id: &str) -> AppResult<Vec<Template>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(projects::store::LIST_TEMPLATES),
                    &[&team_id],
                )
                .await?;
            rows.iter().map(projects::store::row_template).collect()
        })
    }

    fn template(&self, id: &str) -> AppResult<Option<Template>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(projects::store::TEMPLATE_BY_ID),
                    &[&id],
                )
                .await?;
            row.as_ref().map(projects::store::row_template).transpose()
        })
    }

    fn insert_template(&self, item: &Template, credential_ids: &[String]) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            transaction
                .execute(
                    &store::sql::postgres(projects::store::INSERT_TEMPLATE),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.name,
                        &item.description,
                        &item.tool,
                        &item.project_id,
                        &item.inventory_id,
                        &item.credential_id,
                        &item.environment_id,
                        &(item.no_environment as i32),
                        &item.entrypoint,
                        &item.extra_vars,
                        &item.spec,
                        &item.created_at,
                        &(item.update_on_launch as i32),
                        &(item.admin_saved as i32),
                        &(item.prompt_on_launch as i32),
                        &item.prompt_fields,
                        &item.group_id,
                        &(item.fact_cache as i32),
                        &item.notify_recipients,
                        &item.notify_events,
                    ],
                )
                .await?;
            projects::store::postgres_write_template_credentials(
                transaction.inner(),
                &item.id,
                credential_ids,
            )
            .await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn update_template(&self, item: &Template, credential_ids: &[String]) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            let changed = transaction
                .execute(
                    &store::sql::postgres(projects::store::UPDATE_TEMPLATE),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.name,
                        &item.description,
                        &item.tool,
                        &item.project_id,
                        &item.inventory_id,
                        &item.credential_id,
                        &item.environment_id,
                        &(item.no_environment as i32),
                        &item.entrypoint,
                        &item.extra_vars,
                        &item.spec,
                        &(item.update_on_launch as i32),
                        &(item.admin_saved as i32),
                        &(item.prompt_on_launch as i32),
                        &item.prompt_fields,
                        &item.group_id,
                        &(item.fact_cache as i32),
                        &item.notify_recipients,
                        &item.notify_events,
                    ],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            projects::store::postgres_write_template_credentials(
                transaction.inner(),
                &item.id,
                credential_ids,
            )
            .await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn delete_template(&self, id: &str, team_id: &str) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            let changed = transaction
                .execute(
                    &store::sql::postgres(projects::store::DELETE_TEMPLATE),
                    &[&id, &team_id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            transaction
                .execute(
                    &store::sql::postgres(projects::store::DELETE_TEMPLATE_SCHEDULES),
                    &[&id],
                )
                .await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn template_credential_ids(&self, template_id: &str) -> AppResult<Vec<String>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(projects::store::TEMPLATE_CREDENTIAL_IDS),
                    &[&template_id],
                )
                .await?;
            Ok(rows.iter().map(|row| row.get(0)).collect())
        })
    }

    fn list_template_credential_links(&self, team_id: &str) -> AppResult<Vec<(String, String)>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(projects::store::LIST_TEMPLATE_CREDENTIAL_LINKS),
                    &[&team_id],
                )
                .await?;
            Ok(rows.iter().map(|row| (row.get(0), row.get(1))).collect())
        })
    }

    fn list_template_groups(&self, team_id: &str) -> AppResult<Vec<TemplateGroup>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(projects::store::LIST_TEMPLATE_GROUPS),
                    &[&team_id],
                )
                .await?;
            rows.iter()
                .map(projects::store::row_template_group)
                .collect()
        })
    }

    fn template_group(&self, id: &str) -> AppResult<Option<TemplateGroup>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(projects::store::TEMPLATE_GROUP_BY_ID),
                    &[&id],
                )
                .await?;
            row.as_ref()
                .map(projects::store::row_template_group)
                .transpose()
        })
    }

    fn insert_template_group(&self, item: &TemplateGroup) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let position = projects::template_group_position(item.position)?;
            let transaction = client.transaction().await?;
            let rows = transaction
                .query(
                    &store::sql::postgres(projects::store::LIST_TEMPLATE_GROUPS),
                    &[&item.team_id],
                )
                .await?;
            let groups: Vec<TemplateGroup> = rows
                .iter()
                .map(projects::store::row_template_group)
                .collect::<AppResult<_>>()?;
            if let Some(group) = groups
                .iter()
                .find(|group| group.position == i64::from(position))
            {
                let used: HashSet<i64> = groups.iter().map(|group| group.position).collect();
                let mut candidate = 0i64;
                while used.contains(&candidate) {
                    candidate = candidate.saturating_add(1);
                }
                let free = projects::template_group_position(candidate)?;
                transaction
                    .execute(
                        &store::sql::postgres(projects::store::UPDATE_TEMPLATE_GROUP_POSITION),
                        &[&group.id, &group.team_id, &free],
                    )
                    .await?;
            }
            transaction
                .execute(
                    &store::sql::postgres(projects::store::INSERT_TEMPLATE_GROUP),
                    &[&item.id, &item.team_id, &item.name, &position],
                )
                .await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn update_template_group(&self, item: &TemplateGroup) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let position = projects::template_group_position(item.position)?;
            let transaction = client.transaction().await?;
            let row = transaction
                .query_opt(
                    &store::sql::postgres(projects::store::TEMPLATE_GROUP_BY_ID),
                    &[&item.id],
                )
                .await?;
            let existing = row
                .as_ref()
                .map(projects::store::row_template_group)
                .transpose()?
                .ok_or(ApiError::NotFound)?;
            if existing.team_id != item.team_id {
                return Err(ApiError::NotFound);
            }
            if existing.position != i64::from(position) {
                shift_template_group(&transaction, item, position).await?;
            }
            let changed = transaction
                .execute(
                    &store::sql::postgres(projects::store::UPDATE_TEMPLATE_GROUP),
                    &[&item.id, &item.team_id, &item.name, &position],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            transaction.commit().await?;
            Ok(())
        })
    }

    fn delete_template_group(&self, id: &str, team_id: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(projects::store::DELETE_TEMPLATE_GROUP),
                    &[&id, &team_id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn replace_template_groups(
        &self,
        team_id: &str,
        items: &[TemplateGroupDraft],
    ) -> AppResult<Vec<TemplateGroup>> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            let existing = list_template_groups(&transaction, team_id).await?;
            let existing_ids: HashSet<&str> =
                existing.iter().map(|group| group.id.as_str()).collect();
            let keep = kept_template_groups(items, &existing_ids)?;
            delete_missing_template_groups(&transaction, team_id, &existing, &keep).await?;
            park_template_groups(&transaction, team_id, items, &existing_ids).await?;
            write_template_groups(&transaction, team_id, items, &existing_ids).await?;
            let groups = list_template_groups(&transaction, team_id).await?;
            debug_assert!(groups.iter().enumerate().all(|(index, group)| {
                i64::try_from(index).is_ok_and(|position| position == group.position)
            }));
            transaction.commit().await?;
            Ok(groups)
        })
    }

    fn list_hooks(&self, team_id: &str) -> AppResult<Vec<Hook>> {
        self.with_client(|client| async move {
            let rows = client
                .query(&store::sql::postgres(store::hooks::LIST_HOOKS), &[&team_id])
                .await?;
            rows.iter().map(store::hooks::row_hook).collect()
        })
    }

    fn hook(&self, id: &str) -> AppResult<Option<Hook>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(&store::sql::postgres(store::hooks::HOOK_BY_ID), &[&id])
                .await?;
            row.as_ref().map(store::hooks::row_hook).transpose()
        })
    }

    fn insert_hook(&self, item: &Hook) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(store::hooks::INSERT_HOOK),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.name,
                        &item.token,
                        &item.match_alertname,
                        &item.match_status,
                        &item.template_id,
                        &item.workflow_id,
                        &item.extra_vars,
                        &(item.enabled as i32),
                        &item.created_at,
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn update_hook(&self, item: &Hook) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(store::hooks::UPDATE_HOOK),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.name,
                        &item.match_alertname,
                        &item.match_status,
                        &item.template_id,
                        &item.workflow_id,
                        &item.extra_vars,
                    ],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn delete_hook(&self, id: &str, team_id: &str) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let tx = client.transaction().await?;
            let changed = tx
                .execute(
                    &store::sql::postgres(store::hooks::DELETE_HOOK),
                    &[&id, &team_id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            tx.execute(
                &store::sql::postgres(store::deliveries::DELETE_DELIVERIES_FOR_HOOK),
                &[&id],
            )
            .await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn list_deliveries(&self, team_id: &str, limit: i64) -> AppResult<Vec<Delivery>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(store::deliveries::LIST_DELIVERIES),
                    &[&team_id, &limit],
                )
                .await?;
            rows.iter().map(store::deliveries::row_delivery).collect()
        })
    }

    fn insert_delivery(&self, item: &NewDelivery<'_>) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(store::deliveries::INSERT_DELIVERY),
                    &[
                        &item.id,
                        &item.hook_id,
                        &item.status,
                        &item.summary,
                        &item.payload,
                        &item.job_id,
                        &item.workflow_job_id,
                        &db::now(),
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn prune_hook_deliveries(&self, cutoff: &str, keep: i64, limit: i64) -> AppResult<usize> {
        self.with_client(|mut client| async move {
            let tx = client.transaction().await?;
            let expired = tx
                .execute(
                    &store::sql::postgres(store::deliveries::PRUNE_EXPIRED_DELIVERIES),
                    &[&cutoff, &limit],
                )
                .await?;
            let mut removed = usize::try_from(expired).unwrap_or(usize::MAX);
            let remaining = limit.saturating_sub(i64::try_from(removed).unwrap_or(limit));
            if remaining > 0 {
                let over_limit = tx
                    .execute(
                        &store::sql::postgres(store::deliveries::PRUNE_OVER_LIMIT_DELIVERIES),
                        &[&keep, &remaining],
                    )
                    .await?;
                removed = removed.saturating_add(usize::try_from(over_limit).unwrap_or(usize::MAX));
            }
            tx.commit().await?;
            Ok(removed)
        })
    }

    fn list_mail_deliveries(&self, team_id: &str, limit: i64) -> AppResult<Vec<MailDelivery>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(crate::features::mail::store::LIST_MAIL_DELIVERIES),
                    &[&team_id, &limit],
                )
                .await?;
            rows.iter()
                .map(crate::features::mail::store::row_mail_delivery)
                .collect()
        })
    }

    fn insert_mail_delivery(&self, item: &NewMailDelivery<'_>) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(crate::features::mail::store::INSERT_MAIL_DELIVERY),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.kind,
                        &item.target_id,
                        &item.template_name,
                        &item.recipients,
                        &item.status,
                        &item.error,
                        &db::now(),
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn prune_mail_deliveries(&self, cutoff: &str, keep: i64, limit: i64) -> AppResult<usize> {
        self.with_client(|mut client| async move {
            let tx = client.transaction().await?;
            let expired = tx
                .execute(
                    &store::sql::postgres(
                        crate::features::mail::store::PRUNE_EXPIRED_MAIL_DELIVERIES,
                    ),
                    &[&cutoff, &limit],
                )
                .await?;
            let mut removed = usize::try_from(expired).unwrap_or(usize::MAX);
            let remaining = limit.saturating_sub(i64::try_from(removed).unwrap_or(limit));
            if remaining > 0 {
                let over_limit = tx
                    .execute(
                        &store::sql::postgres(
                            crate::features::mail::store::PRUNE_OVER_LIMIT_MAIL_DELIVERIES,
                        ),
                        &[&keep, &remaining],
                    )
                    .await?;
                removed = removed.saturating_add(usize::try_from(over_limit).unwrap_or(usize::MAX));
            }
            tx.commit().await?;
            Ok(removed)
        })
    }

    fn insert_activity(&self, item: &Activity) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(activity::store::INSERT_ACTIVITY),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.actor,
                        &item.action,
                        &item.object_type,
                        &item.object_id,
                        &item.object_name,
                        &item.result,
                        &item.created_at,
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn list_activity(
        &self,
        team_id: &str,
        query: &ActivityQuery,
    ) -> AppResult<(Vec<Activity>, i64)> {
        let limit = query.limit.clamp(1, 100);
        let offset = query.offset.max(0);
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(&activity::store::list_activity_sql()),
                    &[
                        &team_id,
                        &query.actor,
                        &query.action,
                        &query.object_type,
                        &query.since,
                        &query.until,
                        &limit,
                        &offset,
                    ],
                )
                .await?;
            let items = rows
                .iter()
                .map(activity::store::row_activity)
                .collect::<AppResult<Vec<_>>>()?;
            let total = client
                .query_one(
                    &store::sql::postgres(&activity::store::count_activity_sql()),
                    &[
                        &team_id,
                        &query.actor,
                        &query.action,
                        &query.object_type,
                        &query.since,
                        &query.until,
                    ],
                )
                .await?
                .get(0);
            Ok((items, total))
        })
    }

    fn prune_activity(&self, team_id: &str, keep: i64) -> AppResult<()> {
        let keep = keep.max(0);
        self.with_client(|client| async move {
            if keep == 0 {
                client
                    .execute(
                        &store::sql::postgres(activity::store::DELETE_TEAM_ACTIVITY),
                        &[&team_id],
                    )
                    .await?;
                return Ok(());
            }
            client
                .execute(
                    &store::sql::postgres(activity::store::PRUNE_ACTIVITY),
                    &[&team_id, &(keep - 1)],
                )
                .await?;
            Ok(())
        })
    }

    fn job(&self, id: &str) -> AppResult<Option<Job>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(&store::sql::postgres(&jobs::store::job_by_id_sql()), &[&id])
                .await?;
            row.as_ref().map(jobs::store::row_job).transpose()
        })
    }

    fn open_jobs_for_workflow_run(&self, workflow_job_id: &str) -> AppResult<Vec<String>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(jobs::store::OPEN_JOBS_FOR_WORKFLOW_RUN),
                    &[&workflow_job_id],
                )
                .await?;
            Ok(rows.iter().map(|row| row.get(0)).collect())
        })
    }

    fn open_jobs_for_workflow(&self, workflow_id: &str, team_id: &str) -> AppResult<Vec<String>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(jobs::store::OPEN_JOBS_FOR_WORKFLOW),
                    &[&workflow_id, &team_id],
                )
                .await?;
            Ok(rows.iter().map(|row| row.get(0)).collect())
        })
    }

    fn list_jobs(&self, team_id: &str, query: &JobQuery) -> AppResult<(Vec<Job>, i64)> {
        self.with_client(|client| async move {
            if !query.q.is_empty() {
                return postgres_search_jobs(&client, team_id, query).await;
            }
            let dialect = store::sql::Dialect::Postgres;
            let page = jobs::store::list_jobs_sql(dialect, team_id, query);
            let page_params = page.postgres_params();
            let rows = client
                .query(&store::sql::postgres(&page.sql), &page_params)
                .await?;
            let items = rows
                .iter()
                .map(jobs::store::row_job)
                .collect::<AppResult<Vec<_>>>()?;
            let count = jobs::store::count_jobs_sql(dialect, team_id, query);
            let count_params = count.postgres_params();
            let total: i64 = client
                .query_one(&store::sql::postgres(&count.sql), &count_params)
                .await?
                .get(0);
            Ok((items, jobs::store::bounded_total(total)))
        })
    }

    fn glance_jobs(
        &self,
        team_id: &str,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<jobs::store::GlanceJobs> {
        let limit = limit.clamp(1, 100);
        self.with_client(|client| async move {
            let counts = glance_counts(&client, team_id, cutoff).await?;
            let oldest_pending_at: Option<String> = client
                .query_opt(
                    &store::sql::postgres(jobs::store::OLDEST_PENDING_JOB),
                    &[&team_id],
                )
                .await?
                .map(|row| row.get(0));
            let global_running: i64 = client
                .query_one(&store::sql::postgres(jobs::store::GLOBAL_RUNNING_JOBS), &[])
                .await?
                .get(0);
            let rows = client
                .query(
                    &store::sql::postgres(&jobs::store::busy_jobs_sql()),
                    &[&team_id, &limit],
                )
                .await?;
            let items = rows
                .iter()
                .map(jobs::store::row_job)
                .collect::<AppResult<Vec<_>>>()?;
            let failed_rows = client
                .query(
                    &store::sql::postgres(&jobs::store::failed_jobs_sql()),
                    &[&team_id, &cutoff, &jobs::store::FAILED_JOB_ITEMS_LIMIT],
                )
                .await?;
            let failed_items = failed_rows
                .iter()
                .map(jobs::store::row_job)
                .collect::<AppResult<Vec<_>>>()?;
            Ok(jobs::store::GlanceJobs {
                running: counts.running,
                pending: counts.pending,
                global_running,
                oldest_pending_at,
                failed_24h: counts.failed_24h,
                successful_24h: counts.successful_24h,
                finished_24h: counts.finished_24h,
                items,
                failed_items,
            })
        })
    }

    fn glance_hosts(
        &self,
        team_id: &str,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<jobs::store::GlanceHosts> {
        let limit = limit.clamp(1, 100);
        self.with_client(|client| async move {
            let row = client
                .query_one(
                    &store::sql::postgres(jobs::store::HOST_GLANCE_COUNTS),
                    &[&team_id, &cutoff],
                )
                .await?;
            let failed: i64 = row.get(0);
            let stale: i64 = row.get(1);
            let rows = client
                .query(
                    &store::sql::postgres(&jobs::store::host_glance_sql()),
                    &[&team_id, &cutoff, &limit],
                )
                .await?;
            let items = rows
                .iter()
                .map(jobs::store::row_glance_host)
                .collect::<AppResult<Vec<_>>>()?;
            Ok(jobs::store::GlanceHosts {
                failed,
                stale,
                items,
            })
        })
    }

    fn insert_job(&self, item: &Job) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(jobs::store::INSERT_JOB),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.template_id,
                        &item.workflow_job_id,
                        &item.workflow_node_id,
                        &item.name,
                        &item.tool,
                        &item.status,
                        &item.extra_vars,
                        &item.launched_by,
                        &item.trigger,
                        &item.started_at,
                        &item.finished_at,
                        &item.created_at,
                        &item.parameters,
                        &item.failed_hosts,
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn mark_running(&self, id: &str) -> AppResult<bool> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(jobs::store::MARK_RUNNING),
                    &[&id, &db::now()],
                )
                .await?;
            Ok(changed == 1)
        })
    }

    fn set_failed_hosts(&self, id: &str, failed_hosts: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(jobs::store::SET_FAILED_HOSTS),
                    &[&id, &failed_hosts],
                )
                .await?;
            Ok(())
        })
    }

    fn set_job_parameters(&self, id: &str, parameters: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(jobs::store::SET_JOB_PARAMETERS),
                    &[&id, &parameters],
                )
                .await?;
            Ok(())
        })
    }

    fn finish_job(&self, id: &str, status: &str) -> AppResult<bool> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(jobs::store::FINISH_JOB),
                    &[&id, &status, &db::now()],
                )
                .await?;
            Ok(changed == 1)
        })
    }

    fn prune_job_logs(&self, cutoff: &str, limit: i64) -> AppResult<jobs::store::PrunedJobLogs> {
        self.with_client(|mut client| async move {
            let tx = client.transaction().await?;
            let rows = tx
                .query(
                    &store::sql::postgres(jobs::store::FINISHED_JOBS_WITH_EVENTS_BEFORE),
                    &[&cutoff, &limit],
                )
                .await?;
            let candidates: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
            let delete = store::sql::postgres(jobs::store::DELETE_JOB_EVENTS_LIMIT);
            let mut job_ids = Vec::new();
            let mut events = 0usize;
            let mut budget = jobs::store::PRUNE_MAX_ROWS;
            for id in candidates {
                if budget == 0 {
                    break;
                }
                let wanted = budget;
                let affected = tx.execute(&delete, &[&id, &wanted]).await?;
                let removed = i64::try_from(affected).unwrap_or(i64::MAX);
                events = events.saturating_add(usize::try_from(affected).unwrap_or(usize::MAX));
                budget = budget.saturating_sub(removed);
                if removed < wanted {
                    job_ids.push(id);
                }
            }
            tx.commit().await?;
            Ok(jobs::store::PrunedJobLogs { job_ids, events })
        })
    }

    fn prune_workflow_runs(
        &self,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<workflows::store::PrunedWorkflowRuns> {
        self.with_client(|mut client| async move {
            let tx = client.transaction().await?;
            let rows = tx
                .query(
                    &store::sql::postgres(workflows::store::FINISHED_WORKFLOW_RUNS_BEFORE),
                    &[&cutoff, &limit],
                )
                .await?;
            let run_ids: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
            let delete_nodes =
                store::sql::postgres(workflows::store::DELETE_WORKFLOW_NODES_FOR_RUN);
            let delete_run = store::sql::postgres(workflows::store::DELETE_WORKFLOW_RUN);
            let mut nodes = 0usize;
            for id in &run_ids {
                let affected = tx.execute(&delete_nodes, &[id]).await?;
                nodes = nodes.saturating_add(usize::try_from(affected).unwrap_or(usize::MAX));
                tx.execute(&delete_run, &[id]).await?;
            }
            tx.commit().await?;
            Ok(workflows::store::PrunedWorkflowRuns { run_ids, nodes })
        })
    }

    fn reconcile_interrupted(&self, line: &str) -> AppResult<jobs::store::Interrupted> {
        self.with_client(|mut client| async move {
            let tx = client.transaction().await?;
            let now = db::now();
            let rows = tx
                .query(&store::sql::postgres(jobs::store::INTERRUPTED_JOBS), &[])
                .await?;
            let mut job_ids = Vec::with_capacity(rows.len());
            for row in &rows {
                let id: String = row.get(0);
                tx.execute(
                    &store::sql::postgres(jobs::store::RECONCILE_JOB),
                    &[&id, &now],
                )
                .await?;
                tx.execute(
                    &store::sql::postgres(jobs::store::INSERT_EVENT),
                    &[&id, &now, &"system", &line],
                )
                .await?;
                job_ids.push(id);
            }
            let runs = tx
                .query(
                    &store::sql::postgres(jobs::store::INTERRUPTED_WORKFLOW_JOBS),
                    &[],
                )
                .await?;
            let mut workflow_run_ids = Vec::with_capacity(runs.len());
            for row in &runs {
                let id: String = row.get(0);
                tx.execute(
                    &store::sql::postgres(jobs::store::RECONCILE_WORKFLOW_JOB),
                    &[&id, &now],
                )
                .await?;
                tx.execute(
                    &store::sql::postgres(jobs::store::RECONCILE_WORKFLOW_NODES),
                    &[&id],
                )
                .await?;
                workflow_run_ids.push(id);
            }
            let workflow_jobs = i64::try_from(workflow_run_ids.len()).unwrap_or(i64::MAX);
            tx.commit().await?;
            Ok(jobs::store::Interrupted {
                job_ids,
                workflow_run_ids,
                workflow_jobs,
            })
        })
    }

    fn insert_event(&self, job_id: &str, stream: &str, line: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(jobs::store::INSERT_EVENT),
                    &[&job_id, &db::now(), &stream, &line],
                )
                .await?;
            Ok(())
        })
    }

    fn insert_events(&self, job_id: &str, events: &[jobs::store::NewEvent<'_>]) -> AppResult<()> {
        if events.is_empty() {
            return Ok(());
        }
        let ts = db::now();
        self.with_client(|client| async move {
            let streams: Vec<&str> = events.iter().map(|event| event.stream).collect();
            let lines: Vec<&str> = events.iter().map(|event| event.line).collect();
            let params: [&(dyn ToSql + Sync); 4] = [&job_id, &ts, &streams, &lines];
            client
                .execute(
                    "INSERT INTO job_events (job_id, ts, stream, line)
                     SELECT $1, $2, stream, line
                     FROM unnest($3::text[], $4::text[]) AS batch(stream, line)",
                    &params,
                )
                .await?;
            Ok(())
        })
    }

    fn events_after(&self, job_id: &str, after: i64, limit: i64) -> AppResult<Vec<JobEvent>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(jobs::store::EVENTS_AFTER),
                    &[&job_id, &after, &limit],
                )
                .await?;
            rows.iter().map(jobs::store::row_job_event).collect()
        })
    }

    fn events_all_after(&self, job_id: &str, after: i64, limit: i64) -> AppResult<Vec<JobEvent>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(jobs::store::EVENTS_ALL_AFTER),
                    &[&job_id, &after, &limit],
                )
                .await?;
            rows.iter().map(jobs::store::row_job_event).collect()
        })
    }

    fn ansible_events_after(
        &self,
        job_id: &str,
        after: i64,
        limit: i64,
    ) -> AppResult<Vec<JobEvent>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(jobs::store::ANSIBLE_EVENTS_AFTER),
                    &[&job_id, &after, &limit],
                )
                .await?;
            rows.iter().map(jobs::store::row_job_event).collect()
        })
    }

    fn tofu_events_after(&self, job_id: &str, after: i64, limit: i64) -> AppResult<Vec<JobEvent>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(jobs::store::TOFU_EVENTS_AFTER),
                    &[&job_id, &after, &limit],
                )
                .await?;
            rows.iter().map(jobs::store::row_job_event).collect()
        })
    }

    fn events_count_between(&self, job_id: &str, after: i64, before: i64) -> AppResult<i64> {
        self.with_client(|client| async move {
            let row = client
                .query_one(
                    &store::sql::postgres(jobs::store::EVENTS_COUNT_BETWEEN),
                    &[&job_id, &after, &before],
                )
                .await?;
            Ok(row.get(0))
        })
    }

    fn events_bytes(&self, job_id: &str) -> AppResult<i64> {
        self.with_client(|client| async move {
            let row = client
                .query_one(
                    &store::sql::postgres(jobs::store::events_bytes_sql(
                        store::sql::Dialect::Postgres,
                    )),
                    &[&job_id],
                )
                .await?;
            Ok(row.get(0))
        })
    }

    fn events_last(&self, job_id: &str, limit: i64) -> AppResult<Vec<JobEvent>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(jobs::store::EVENTS_LAST),
                    &[&job_id, &limit],
                )
                .await?;
            let mut events = rows
                .iter()
                .map(jobs::store::row_job_event)
                .collect::<AppResult<Vec<_>>>()?;
            events.reverse();
            Ok(events)
        })
    }

    fn insert_host_results(
        &self,
        job_id: &str,
        team_id: &str,
        inventory_id: Option<&str>,
        runs: &[db::HostRun],
        at: &str,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            let sql = store::sql::postgres(jobs::store::INSERT_HOST_RESULT);
            let latest = store::sql::postgres(jobs::store::UPSERT_HOST_LATEST);
            let inventory = inventory_id.filter(|value| !value.is_empty());
            for run in runs {
                client
                    .execute(
                        &sql,
                        &[
                            &job_id,
                            &team_id,
                            &inventory_id,
                            &run.host,
                            &run.playbook,
                            &run.role,
                            &run.result,
                            &pg_count(run.ok),
                            &pg_count(run.changed),
                            &pg_count(run.failed),
                            &pg_count(run.unreachable),
                            &pg_count(run.skipped),
                            &at,
                        ],
                    )
                    .await?;
                if let Some(inventory_id) = inventory {
                    client
                        .execute(
                            &latest,
                            &[&team_id, &inventory_id, &run.host, &run.result, &at],
                        )
                        .await?;
                }
            }
            Ok(())
        })
    }

    fn host_history(
        &self,
        team_id: &str,
        inventory_id: &str,
        host: &str,
        limit: i64,
        offset: i64,
    ) -> AppResult<(Vec<db::HostHistoryEntry>, i64)> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(jobs::store::HOST_HISTORY),
                    &[&team_id, &inventory_id, &host, &limit, &offset],
                )
                .await?;
            let entries = rows
                .iter()
                .map(jobs::store::row_host_history)
                .collect::<AppResult<Vec<_>>>()?;
            let total: i64 = client
                .query_one(
                    &store::sql::postgres(jobs::store::HOST_HISTORY_COUNT),
                    &[&team_id, &inventory_id, &host],
                )
                .await?
                .get(0);
            Ok((entries, total))
        })
    }

    fn workflow_job(&self, id: &str) -> AppResult<Option<WorkflowJob>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(&workflows::store::workflow_job_by_id_sql()),
                    &[&id],
                )
                .await?;
            row.as_ref()
                .map(workflows::store::row_workflow_job)
                .transpose()
        })
    }

    fn list_workflow_jobs(
        &self,
        team_id: &str,
        workflow_id: &str,
        limit: i64,
    ) -> AppResult<Vec<WorkflowJob>> {
        let limit = limit.clamp(1, 1000);
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(&workflows::store::list_workflow_jobs_sql()),
                    &[&team_id, &workflow_id, &limit],
                )
                .await?;
            rows.iter()
                .map(workflows::store::row_workflow_job)
                .collect()
        })
    }

    fn active_workflow_runs(&self, workflow_id: &str, team_id: &str) -> AppResult<Vec<String>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(workflows::store::ACTIVE_WORKFLOW_RUNS),
                    &[&workflow_id, &team_id],
                )
                .await?;
            Ok(rows.iter().map(|row| row.get(0)).collect())
        })
    }

    fn glance_workflow_runs(
        &self,
        team_id: &str,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<workflows::store::GlanceWorkflowRuns> {
        let limit = limit.clamp(1, 100);
        self.with_client(|client| async move {
            let row = client
                .query_one(
                    &store::sql::postgres(workflows::store::WORKFLOW_GLANCE_COUNTS),
                    &[&team_id, &cutoff],
                )
                .await?;
            let running: i64 = row.get(0);
            let failed: i64 = row.get(1);
            let per_group = (limit.clamp(2, 100) / 2).max(1);
            let mut items = client
                .query(
                    &store::sql::postgres(&workflows::store::workflow_glance_running_sql()),
                    &[&team_id, &per_group],
                )
                .await?
                .iter()
                .map(workflows::store::row_workflow_job)
                .collect::<AppResult<Vec<_>>>()?;
            items.extend(
                client
                    .query(
                        &store::sql::postgres(&workflows::store::workflow_glance_failed_sql()),
                        &[&team_id, &cutoff, &per_group],
                    )
                    .await?
                    .iter()
                    .map(workflows::store::row_workflow_job)
                    .collect::<AppResult<Vec<_>>>()?,
            );
            Ok(workflows::store::GlanceWorkflowRuns {
                running,
                failed,
                items,
            })
        })
    }

    fn insert_workflow_job(&self, item: &WorkflowJob) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(workflows::store::INSERT_WORKFLOW_JOB),
                    &[
                        &item.id,
                        &item.workflow_id,
                        &item.team_id,
                        &item.name,
                        &item.status,
                        &item.extra_vars,
                        &item.launched_by,
                        &item.trigger,
                        &item.created_at,
                        &item.finished_at,
                        &item.graph,
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn set_workflow_status(&self, id: &str, status: &str, finish: bool) -> AppResult<bool> {
        self.with_client(|client| async move {
            let changed = if finish {
                client
                    .execute(
                        &store::sql::postgres(workflows::store::SET_WORKFLOW_STATUS_FINISHED),
                        &[&id, &status, &db::now()],
                    )
                    .await?
            } else {
                client
                    .execute(
                        &store::sql::postgres(workflows::store::SET_WORKFLOW_STATUS),
                        &[&id, &status],
                    )
                    .await?
            };
            Ok(changed == 1)
        })
    }

    fn insert_workflow_node(&self, workflow_job_id: &str, node_id: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(workflows::store::INSERT_WORKFLOW_NODE),
                    &[&workflow_job_id, &node_id],
                )
                .await?;
            Ok(())
        })
    }

    fn set_workflow_node(
        &self,
        workflow_job_id: &str,
        node_id: &str,
        phase: &str,
        job_id: Option<&str>,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(workflows::store::SET_WORKFLOW_NODE),
                    &[&workflow_job_id, &node_id, &phase, &job_id],
                )
                .await?;
            if changed == 0 {
                client
                    .execute(
                        &store::sql::postgres(workflows::store::INSERT_WORKFLOW_NODE_STATE),
                        &[&workflow_job_id, &node_id, &phase, &job_id],
                    )
                    .await?;
            }
            Ok(())
        })
    }

    fn workflow_nodes(&self, workflow_job_id: &str) -> AppResult<Vec<WorkflowNodeRow>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(workflows::store::WORKFLOW_NODES),
                    &[&workflow_job_id],
                )
                .await?;
            rows.iter()
                .map(workflows::store::row_workflow_node)
                .collect()
        })
    }

    fn recent_jobs(&self, team_id: &str, limit: i64) -> AppResult<Vec<Job>> {
        let limit = limit.clamp(1, 100);
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(&jobs::store::recent_jobs_sql()),
                    &[&team_id, &limit],
                )
                .await?;
            rows.iter().map(jobs::store::row_job).collect()
        })
    }

    fn recent_launched_templates(
        &self,
        team_id: &str,
        cutoff: &str,
        limit: i64,
    ) -> AppResult<Vec<jobs::store::LaunchedTemplate>> {
        let limit = limit.clamp(1, 20);
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(jobs::store::RECENT_LAUNCHED_TEMPLATES),
                    &[&team_id, &cutoff, &limit],
                )
                .await?;
            rows.iter()
                .map(jobs::store::row_launched_template)
                .collect()
        })
    }

    fn dashboard_activity(
        &self,
        team_id: &str,
        from: &str,
        to: &str,
        buckets: &[String],
    ) -> AppResult<jobs::store::DashboardActivity> {
        let started_sql = jobs::store::dashboard_started_sql(buckets.len());
        let finished_sql =
            jobs::store::dashboard_finished_sql(store::sql::Dialect::Postgres, buckets.len());
        let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
            vec![&team_id, &from, &to];
        for bucket in buckets {
            params.push(bucket);
        }
        self.with_client(|client| async move {
            let started = client
                .query(&store::sql::postgres(&started_sql), &params)
                .await?;
            let finished = client
                .query(&store::sql::postgres(&finished_sql), &params)
                .await?;
            Ok(jobs::store::DashboardActivity {
                started: started
                    .iter()
                    .map(jobs::store::row_dashboard_bucket)
                    .collect::<AppResult<Vec<_>>>()?,
                finished: finished
                    .iter()
                    .map(jobs::store::row_dashboard_row)
                    .collect::<AppResult<Vec<_>>>()?,
            })
        })
    }

    fn import_report(&self) -> AppResult<Option<serde_json::Value>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(crate::features::operations::store::SETTING),
                    &[&crate::features::operations::REPORT_KEY],
                )
                .await?;
            Ok(row.and_then(|row| {
                let raw: String = row.get(0);
                serde_json::from_str(&raw).ok()
            }))
        })
    }

    fn first_workflow(&self, team_id: &str) -> AppResult<Option<Workflow>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(&workflows::store::first_workflow_sql()),
                    &[&team_id],
                )
                .await?;
            row.as_ref().map(workflows::store::row_workflow).transpose()
        })
    }

    fn first_hook(&self, team_id: &str) -> AppResult<Option<Hook>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(&store::sql::postgres(store::hooks::FIRST_HOOK), &[&team_id])
                .await?;
            row.as_ref().map(store::hooks::row_hook).transpose()
        })
    }

    fn list_workflows(&self, team_id: &str) -> AppResult<Vec<Workflow>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(&workflows::store::list_workflows_sql()),
                    &[&team_id],
                )
                .await?;
            rows.iter().map(workflows::store::row_workflow).collect()
        })
    }

    fn workflow(&self, id: &str) -> AppResult<Option<Workflow>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(&workflows::store::workflow_by_id_sql()),
                    &[&id],
                )
                .await?;
            row.as_ref().map(workflows::store::row_workflow).transpose()
        })
    }

    fn insert_workflow(&self, item: &Workflow) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(workflows::store::INSERT_WORKFLOW),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.name,
                        &item.description,
                        &item.graph,
                        &item.created_at,
                        &(item.admin_saved as i32),
                        &item.version,
                        &item.notify_recipients,
                        &item.notify_events,
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn update_workflow(&self, item: &Workflow, expected_version: Option<i64>) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(workflows::store::UPDATE_WORKFLOW),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.name,
                        &item.description,
                        &item.graph,
                        &(item.admin_saved as i32),
                        &expected_version,
                        &item.notify_recipients,
                        &item.notify_events,
                    ],
                )
                .await?;
            if changed == 0 {
                let row = client
                    .query_opt(
                        &store::sql::postgres(&workflows::store::workflow_by_id_sql()),
                        &[&item.id],
                    )
                    .await?;
                if let Some(row) = row {
                    let current = workflows::store::row_workflow(&row)?;
                    if current.team_id == item.team_id {
                        return Err(ApiError::conflict_vars(
                            "workflow_changed",
                            [("version", current.version.to_string())],
                        ));
                    }
                }
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn delete_workflow(&self, id: &str, team_id: &str) -> AppResult<()> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            let changed = transaction
                .execute(
                    &store::sql::postgres(workflows::store::DELETE_WORKFLOW),
                    &[&id, &team_id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            transaction
                .execute(
                    &store::sql::postgres(workflows::store::DELETE_WORKFLOW_NODES_FOR_WORKFLOW),
                    &[&id],
                )
                .await?;
            transaction
                .execute(
                    &store::sql::postgres(workflows::store::DELETE_WORKFLOW_JOBS_FOR_WORKFLOW),
                    &[&id],
                )
                .await?;
            transaction
                .execute(
                    &store::sql::postgres(schedules::store::DELETE_SCHEDULES_FOR),
                    &[&"workflow", &id],
                )
                .await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn workflow_team(&self, id: &str) -> AppResult<Option<String>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(workflows::store::WORKFLOW_TEAM),
                    &[&id],
                )
                .await?;
            Ok(row.map(|row| row.get(0)))
        })
    }

    fn list_team_schedules(&self, team_id: &str) -> AppResult<Vec<(Schedule, String)>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(&schedules::store::list_team_schedules_sql()),
                    &[&team_id],
                )
                .await?;
            rows.iter()
                .map(|row| Ok((schedules::store::row_schedule(row)?, row.try_get(22)?)))
                .collect()
        })
    }

    fn schedule(&self, id: &str) -> AppResult<Option<Schedule>> {
        self.with_client(|client| async move {
            let row = client
                .query_opt(
                    &store::sql::postgres(&schedules::store::schedule_by_id_sql()),
                    &[&id],
                )
                .await?;
            row.as_ref().map(schedules::store::row_schedule).transpose()
        })
    }

    fn list_schedules(&self, kind: &str, target_id: &str) -> AppResult<Vec<Schedule>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(&schedules::store::list_schedules_sql()),
                    &[&kind, &target_id],
                )
                .await?;
            rows.iter().map(schedules::store::row_schedule).collect()
        })
    }

    fn insert_schedule(&self, item: &Schedule) -> AppResult<()> {
        let end_count = item.end_count.map(|count| count as i32);
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(schedules::store::INSERT_SCHEDULE),
                    &[
                        &item.id,
                        &item.team_id,
                        &item.name,
                        &item.target_kind,
                        &item.target_id,
                        &item.timezone,
                        &item.start_date,
                        &item.start_time,
                        &item.frequency,
                        &item.weekdays,
                        &item.end_kind,
                        &end_count,
                        &item.end_date,
                        &(item.enabled as i32),
                        &item.next_run_at,
                        &item.missed_at,
                        &(item.occurrence_count as i32),
                        &item.created_by,
                        &item.created_at,
                        &item.updated_at,
                        &item.updated_by,
                        &item.launch_block,
                    ],
                )
                .await?;
            Ok(())
        })
    }

    fn update_schedule(&self, item: &Schedule) -> AppResult<()> {
        let end_count = item.end_count.map(|count| count as i32);
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(schedules::store::UPDATE_SCHEDULE),
                    &[
                        &item.id,
                        &item.name,
                        &item.timezone,
                        &item.start_date,
                        &item.start_time,
                        &item.frequency,
                        &item.weekdays,
                        &item.end_kind,
                        &end_count,
                        &item.end_date,
                        &(item.enabled as i32),
                        &item.next_run_at,
                        &item.missed_at,
                        &(item.occurrence_count as i32),
                        &item.updated_at,
                        &item.updated_by,
                        &item.launch_block,
                        &item.team_id,
                    ],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn delete_schedule(&self, id: &str, team_id: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(schedules::store::DELETE_SCHEDULE),
                    &[&id, &team_id],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn set_schedule_enabled(
        &self,
        id: &str,
        team_id: &str,
        enabled: bool,
        next_run_at: Option<&str>,
        occurrence_count: i64,
    ) -> AppResult<()> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(schedules::store::SET_SCHEDULE_ENABLED),
                    &[
                        &id,
                        &team_id,
                        &(enabled as i32),
                        &next_run_at,
                        &(occurrence_count as i32),
                        &db::now(),
                    ],
                )
                .await?;
            if changed == 0 {
                return Err(ApiError::NotFound);
            }
            Ok(())
        })
    }

    fn claim_missed(&self, id: &str, team_id: &str) -> AppResult<Option<String>> {
        self.with_client(|mut client| async move {
            let transaction = client.transaction().await?;
            let row = transaction
                .query_opt(
                    &store::sql::postgres(schedules::store::claim_missed_sql(
                        store::sql::Dialect::Postgres,
                    )),
                    &[&id, &team_id],
                )
                .await?;
            let Some(row) = row else {
                return Ok(None);
            };
            let missed_at: String = row.get(0);
            transaction
                .execute(
                    &store::sql::postgres(schedules::store::CLEAR_MISSED),
                    &[&id, &team_id, &db::now()],
                )
                .await?;
            transaction.commit().await?;
            Ok(Some(missed_at))
        })
    }

    fn restore_missed(&self, id: &str, team_id: &str, missed_at: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(schedules::store::RESTORE_MISSED),
                    &[&id, &team_id, &missed_at, &db::now()],
                )
                .await?;
            Ok(())
        })
    }

    fn due_schedules(&self, now: &str) -> AppResult<Vec<Schedule>> {
        self.with_client(|client| async move {
            let rows = client
                .query(
                    &store::sql::postgres(&schedules::store::due_schedules_sql()),
                    &[&now],
                )
                .await?;
            rows.iter().map(schedules::store::row_schedule).collect()
        })
    }

    fn claim_schedule(&self, id: &str, expected_next_run_at: &str) -> AppResult<bool> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(schedules::store::CLAIM_SCHEDULE),
                    &[&id, &expected_next_run_at, &db::now()],
                )
                .await?;
            Ok(changed == 1)
        })
    }

    fn release_schedule_claim(&self, id: &str, expected_next_run_at: &str) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(schedules::store::RELEASE_SCHEDULE_CLAIM),
                    &[&id, &expected_next_run_at, &db::now()],
                )
                .await?;
            Ok(())
        })
    }

    fn clear_schedule_claims(&self) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(schedules::store::CLEAR_SCHEDULE_CLAIMS),
                    &[],
                )
                .await?;
            Ok(())
        })
    }

    fn finish_schedule_claim(
        &self,
        id: &str,
        expected_next_run_at: &str,
        next_run_at: Option<&str>,
        occurrence_count: i64,
    ) -> AppResult<bool> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(schedules::store::FINISH_SCHEDULE_CLAIM),
                    &[
                        &id,
                        &next_run_at,
                        &(occurrence_count as i32),
                        &db::now(),
                        &expected_next_run_at,
                    ],
                )
                .await?;
            Ok(changed == 1)
        })
    }

    fn advance_schedule(
        &self,
        id: &str,
        expected_next_run_at: &str,
        next_run_at: Option<&str>,
        occurrence_count: i64,
    ) -> AppResult<bool> {
        self.with_client(|client| async move {
            let changed = client
                .execute(
                    &store::sql::postgres(schedules::store::ADVANCE_SCHEDULE),
                    &[
                        &id,
                        &next_run_at,
                        &(occurrence_count as i32),
                        &db::now(),
                        &expected_next_run_at,
                    ],
                )
                .await?;
            Ok(changed == 1)
        })
    }

    fn note_miss(&self, id: &str, missed_at: Option<&str>) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(schedules::store::NOTE_MISS),
                    &[&id, &missed_at, &db::now()],
                )
                .await?;
            Ok(())
        })
    }

    fn set_launch_block(&self, id: &str, reason: Option<&str>) -> AppResult<()> {
        self.with_client(|client| async move {
            client
                .execute(
                    &store::sql::postgres(schedules::store::SET_LAUNCH_BLOCK),
                    &[&id, &reason, &db::now()],
                )
                .await?;
            Ok(())
        })
    }
}

async fn list_template_groups(
    transaction: &PgTransaction<'_>,
    team_id: &str,
) -> AppResult<Vec<TemplateGroup>> {
    let rows = transaction
        .query(
            &store::sql::postgres(projects::store::LIST_TEMPLATE_GROUPS),
            &[&team_id],
        )
        .await?;
    rows.iter()
        .map(projects::store::row_template_group)
        .collect()
}

async fn shift_template_group(
    transaction: &PgTransaction<'_>,
    item: &TemplateGroup,
    position: i32,
) -> AppResult<()> {
    transaction
        .execute(
            &store::sql::postgres(projects::store::UPDATE_TEMPLATE_GROUP_POSITION),
            &[&item.id, &item.team_id, &-1i32],
        )
        .await?;
    let groups = list_template_groups(transaction, &item.team_id).await?;
    let Some(group) = groups
        .iter()
        .find(|group| group.position == i64::from(position))
    else {
        return Ok(());
    };
    let used: HashSet<i64> = groups.iter().map(|group| group.position).collect();
    let mut candidate = 0i64;
    while used.contains(&candidate) {
        candidate = candidate.saturating_add(1);
    }
    let free = projects::template_group_position(candidate)?;
    transaction
        .execute(
            &store::sql::postgres(projects::store::UPDATE_TEMPLATE_GROUP_POSITION),
            &[&group.id, &group.team_id, &free],
        )
        .await?;
    Ok(())
}

fn kept_template_groups<'a>(
    items: &'a [TemplateGroupDraft],
    existing_ids: &HashSet<&str>,
) -> AppResult<HashSet<&'a str>> {
    let mut names = HashSet::new();
    for item in items {
        if !names.insert(require_name(&item.name)?) {
            return Err(ApiError::bad("that_name_is_already_used_in_this_team"));
        }
    }
    Ok(items
        .iter()
        .filter_map(|item| item.id.as_deref())
        .filter(|id| existing_ids.contains(*id))
        .collect())
}

async fn delete_missing_template_groups(
    transaction: &PgTransaction<'_>,
    team_id: &str,
    existing: &[TemplateGroup],
    keep: &HashSet<&str>,
) -> AppResult<()> {
    for group in existing {
        if keep.contains(group.id.as_str()) {
            continue;
        }
        transaction
            .execute(
                &store::sql::postgres(projects::store::DELETE_TEMPLATE_GROUP),
                &[&group.id, &team_id],
            )
            .await?;
    }
    Ok(())
}

async fn park_template_groups(
    transaction: &PgTransaction<'_>,
    team_id: &str,
    items: &[TemplateGroupDraft],
    existing_ids: &HashSet<&str>,
) -> AppResult<()> {
    for (index, item) in items.iter().enumerate() {
        let Some(id) = item.id.as_deref() else {
            continue;
        };
        if !existing_ids.contains(id) {
            continue;
        }
        let temp = format!("__koreograf_tmp_{index}_{}", Uuid::new_v4());
        let temp_position = -i32::try_from(index).unwrap_or(i32::MAX) - 1;
        transaction
            .execute(
                &store::sql::postgres(projects::store::UPDATE_TEMPLATE_GROUP),
                &[&id, &team_id, &temp, &temp_position],
            )
            .await?;
    }
    Ok(())
}

async fn write_template_groups(
    transaction: &PgTransaction<'_>,
    team_id: &str,
    items: &[TemplateGroupDraft],
    existing_ids: &HashSet<&str>,
) -> AppResult<()> {
    let mut position = 0i32;
    for item in items {
        let name = require_name(&item.name)?;
        match item.id.as_deref() {
            Some(id) if existing_ids.contains(id) => {
                transaction
                    .execute(
                        &store::sql::postgres(projects::store::UPDATE_TEMPLATE_GROUP),
                        &[&id, &team_id, &name, &position],
                    )
                    .await?;
            }
            Some(_) => continue,
            None => {
                let id = Uuid::new_v4().to_string();
                transaction
                    .execute(
                        &store::sql::postgres(projects::store::INSERT_TEMPLATE_GROUP),
                        &[&id, &team_id, &name, &position],
                    )
                    .await?;
            }
        }
        position += 1;
    }
    Ok(())
}

struct GlanceCounts {
    running: i64,
    pending: i64,
    failed_24h: i64,
    successful_24h: i64,
    finished_24h: i64,
}

async fn glance_counts(client: &PgClient, team_id: &str, cutoff: &str) -> AppResult<GlanceCounts> {
    let counts = client
        .query(
            &store::sql::postgres(jobs::store::BUSY_JOB_COUNTS),
            &[&team_id],
        )
        .await?;
    let mut running = 0;
    let mut pending = 0;
    for row in &counts {
        let status: String = row.get(0);
        let count: i64 = row.get(1);
        match status.as_str() {
            "running" => running = count,
            "pending" => pending = count,
            _ => {}
        }
    }
    let finished = client
        .query(
            &store::sql::postgres(jobs::store::FINISHED_JOB_COUNTS),
            &[&team_id, &cutoff],
        )
        .await?;
    let mut failed_24h = 0;
    let mut successful_24h = 0;
    let mut finished_24h = 0;
    for row in &finished {
        let status: String = row.get(0);
        let count: i64 = row.get(1);
        finished_24h += count;
        match status.as_str() {
            "failed" => failed_24h = count,
            "successful" => successful_24h = count,
            _ => {}
        }
    }
    Ok(GlanceCounts {
        running,
        pending,
        failed_24h,
        successful_24h,
        finished_24h,
    })
}

#[cfg(test)]
mod read_pool_tests {
    #![allow(
        clippy::indexing_slicing,
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        reason = "test modules use fixed fixture indices and long arrange blocks"
    )]
    use std::sync::mpsc;
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_read_finishes_while_the_writer_is_locked() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-read-pool-{nanos}"));
        std::fs::create_dir_all(&dir).expect("temp directory");
        let backend = Arc::new(SqliteBackend::open(&sqlite_path(&dir)).expect("sqlite backend"));
        {
            let conn = backend.conn.lock().expect("connection");
            conn.execute(
                "INSERT INTO users
                    (id, username, display_name, password_hash, auth_source,
                     is_admin, disabled, created_at)
                 VALUES
                    ('reader', 'reader', 'Reader', NULL, 'local', 0, 0,
                     '2020-01-01T00:00:00Z')",
                [],
            )
            .expect("a user");
        }
        let writer = backend.conn.lock().expect("writer");
        let (tx, rx) = mpsc::channel();
        let reader = backend.clone();
        let handle = std::thread::spawn(move || {
            let users = reader.list_users();
            let _ = tx.send(users.map(|rows| rows.len()).ok());
        });
        let result = rx.recv_timeout(Duration::from_secs(2));
        drop(writer);
        assert_eq!(result, Ok(Some(1)));
        handle.join().expect("reader thread");
        drop(backend);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod admin_race_tests {
    #![allow(
        clippy::indexing_slicing,
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        reason = "test modules use fixed fixture indices and long arrange blocks"
    )]
    use std::sync::{Arc, Barrier};

    use super::*;

    fn backend(label: &str) -> (Arc<SqliteBackend>, std::path::PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-{label}-{nanos}"));
        std::fs::create_dir_all(&dir).expect("temp directory");
        let backend = SqliteBackend::open(&sqlite_path(&dir)).expect("sqlite backend");
        let conn = backend.conn.lock().expect("connection");
        conn.execute_batch(
            "INSERT INTO users
                (id, username, display_name, password_hash, auth_source,
                 is_admin, disabled, created_at)
             VALUES
                ('first', 'first', 'First', NULL, 'local', 1, 0, '2020-01-01T00:00:00Z'),
                ('second', 'second', 'Second', NULL, 'local', 1, 0, '2020-01-01T00:00:00Z');",
        )
        .expect("two administrators");
        drop(conn);
        (Arc::new(backend), dir)
    }

    fn active_admins(backend: &SqliteBackend) -> i64 {
        let conn = backend.conn.lock().expect("connection");
        conn.query_row(
            "SELECT COUNT(*) FROM users WHERE is_admin = 1 AND disabled = 0",
            [],
            |row| row.get(0),
        )
        .expect("active administrators")
    }

    fn race<T, F>(backend: &Arc<SqliteBackend>, first: T, second: T, run: F) -> (bool, bool)
    where
        T: Send + 'static,
        F: Fn(&SqliteBackend, T) -> bool + Send + Sync + 'static,
    {
        let barrier = Arc::new(Barrier::new(2));
        let run = Arc::new(run);
        let mut handles = Vec::new();
        for id in [first, second] {
            let backend = backend.clone();
            let barrier = barrier.clone();
            let run = run.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                run(&backend, id)
            }));
        }
        let mut results = handles
            .into_iter()
            .map(|handle| handle.join().expect("thread"));
        (
            results.next().expect("first result"),
            results.next().expect("second result"),
        )
    }

    #[test]
    fn two_guarded_demotions_leave_one_active_admin() {
        let (backend, dir) = backend("admin-demote-race");
        let (first, second) = race(
            &backend,
            ("first", "second"),
            ("second", "first"),
            |backend, (id, name)| {
                backend
                    .update_user_guarded(id, name, false, false, None)
                    .expect("guarded demotion")
            },
        );
        assert_eq!(first as usize + second as usize, 1);
        assert_eq!(active_admins(&backend), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn two_guarded_disables_leave_one_active_admin() {
        let (backend, dir) = backend("admin-disable-race");
        let (first, second) = race(
            &backend,
            ("first", "second"),
            ("second", "first"),
            |backend, (id, name)| {
                backend
                    .update_user_guarded(id, name, true, true, None)
                    .expect("guarded disable")
            },
        );
        assert_eq!(first as usize + second as usize, 1);
        assert_eq!(active_admins(&backend), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn two_guarded_deletes_leave_one_active_admin() {
        let (backend, dir) = backend("admin-delete-race");
        let (first, second) = race(
            &backend,
            ("first", "second"),
            ("second", "first"),
            |backend, (_, target)| backend.delete_user_guarded(target).expect("guarded delete"),
        );
        assert_eq!(first as usize + second as usize, 1);
        assert_eq!(active_admins(&backend), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod migration_tests {
    #![allow(
        clippy::indexing_slicing,
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        reason = "test modules use fixed fixture indices and long arrange blocks"
    )]
    use super::*;

    async fn postgres_version(client: &tokio_postgres::Client) -> u32 {
        let value: String = client
            .query_one(
                "SELECT value FROM schema_meta WHERE key = 'schema_version'",
                &[],
            )
            .await
            .expect("schema version")
            .get(0);
        value.parse().expect("version number")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failing_migration_keeps_the_postgres_version() {
        let Ok(url) = std::env::var("KOREOGRAF_TEST_POSTGRES_URL") else {
            eprintln!("skipping PostgreSQL test: KOREOGRAF_TEST_POSTGRES_URL is not set");
            return;
        };
        if url.trim().is_empty() {
            eprintln!("skipping PostgreSQL test: KOREOGRAF_TEST_POSTGRES_URL is empty");
            return;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let name = format!("koreograf_migration_{}_{nanos}", std::process::id());
        let mut base = url::Url::parse(&url).expect("test postgres url");
        let mut admin_url = base.clone();
        admin_url.set_path("/postgres");
        let (admin, admin_connection) =
            tokio_postgres::connect(admin_url.as_str(), tokio_postgres::NoTls)
                .await
                .expect("postgres admin connection");
        tokio::spawn(async move {
            let _ = admin_connection.await;
        });
        admin
            .batch_execute(&format!("CREATE DATABASE \"{name}\""))
            .await
            .expect("create database");
        base.set_path(&format!("/{name}"));
        let (client, connection) = tokio_postgres::connect(base.as_str(), tokio_postgres::NoTls)
            .await
            .expect("postgres connection");
        tokio::spawn(async move {
            let _ = connection.await;
        });

        db::ensure_postgres_schema(&client)
            .await
            .expect("baseline schema");
        assert_eq!(postgres_version(&client).await, db::SCHEMA_VERSION);

        let migrations = [db::Migration {
            version: db::SCHEMA_VERSION + 1,
            name: "9999_broken",
            sql: "CREATE TABLE broken (id TEXT",
        }];
        assert!(
            db::apply_postgres_migrations(&client, &migrations, db::SCHEMA_VERSION)
                .await
                .is_err()
        );
        assert_eq!(postgres_version(&client).await, db::SCHEMA_VERSION);
        let broken: Option<String> = client
            .query_opt("SELECT to_regclass('broken')::text", &[])
            .await
            .expect("table lookup")
            .and_then(|row| row.get(0));
        assert!(broken.is_none());

        drop(client);
        admin
            .execute(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
                 WHERE datname = $1 AND pid <> pg_backend_pid()",
                &[&name],
            )
            .await
            .expect("terminate connections");
        admin
            .batch_execute(&format!("DROP DATABASE \"{name}\""))
            .await
            .expect("drop database");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_workflow_run_graph_migration_copies_the_current_workflow_graph() {
        let Ok(url) = std::env::var("KOREOGRAF_TEST_POSTGRES_URL") else {
            eprintln!("skipping PostgreSQL test: KOREOGRAF_TEST_POSTGRES_URL is not set");
            return;
        };
        if url.trim().is_empty() {
            eprintln!("skipping PostgreSQL test: KOREOGRAF_TEST_POSTGRES_URL is empty");
            return;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let name = format!("koreograf_run_graph_{}_{nanos}", std::process::id());
        let mut base = url::Url::parse(&url).expect("test postgres url");
        let mut admin_url = base.clone();
        admin_url.set_path("/postgres");
        let (admin, admin_connection) =
            tokio_postgres::connect(admin_url.as_str(), tokio_postgres::NoTls)
                .await
                .expect("postgres admin connection");
        tokio::spawn(async move {
            let _ = admin_connection.await;
        });
        admin
            .batch_execute(&format!("CREATE DATABASE \"{name}\""))
            .await
            .expect("create database");
        base.set_path(&format!("/{name}"));
        let (client, connection) = tokio_postgres::connect(base.as_str(), tokio_postgres::NoTls)
            .await
            .expect("postgres connection");
        tokio::spawn(async move {
            let _ = connection.await;
        });

        client
            .batch_execute(
                "CREATE TABLE IF NOT EXISTS schema_meta (
                   key TEXT PRIMARY KEY,
                   value TEXT NOT NULL
                 )",
            )
            .await
            .expect("schema meta");
        db::apply_postgres_migrations(&client, &db::POSTGRES_MIGRATIONS[..25], 0)
            .await
            .expect("schema 25");
        client
            .batch_execute(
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
            .await
            .expect("old rows");
        db::apply_postgres_migrations(&client, db::POSTGRES_MIGRATIONS, 25)
            .await
            .expect("schema 26");
        assert_eq!(postgres_version(&client).await, db::SCHEMA_VERSION);
        let graph: String = client
            .query_one("SELECT graph FROM workflow_jobs WHERE id = 'snap-run'", &[])
            .await
            .expect("snap-run")
            .get(0);
        assert_eq!(
            graph,
            "{\"nodes\":[{\"id\":\"a\",\"template_id\":\"t\",\"name\":\"A\"}],\"edges\":[]}"
        );
        let empty: String = client
            .query_one(
                "SELECT graph FROM workflow_jobs WHERE id = 'snap-empty-run'",
                &[],
            )
            .await
            .expect("snap-empty-run")
            .get(0);
        assert_eq!(empty, "{\"nodes\":[],\"edges\":[]}");
        let orphan: String = client
            .query_one(
                "SELECT graph FROM workflow_jobs WHERE id = 'snap-orphan'",
                &[],
            )
            .await
            .expect("snap-orphan")
            .get(0);
        assert_eq!(orphan, "{}");

        drop(client);
        admin
            .execute(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
                 WHERE datname = $1 AND pid <> pg_backend_pid()",
                &[&name],
            )
            .await
            .expect("terminate connections");
        admin
            .batch_execute(&format!("DROP DATABASE \"{name}\""))
            .await
            .expect("drop database");
    }
}
