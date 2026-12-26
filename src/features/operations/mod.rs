//! Saved admin settings, installation archives and imports, the experimental
//! PostgreSQL migration, and the Prometheus scrape.

mod model;
mod routes;
mod service;
pub(crate) mod store;

#[cfg(test)]
mod tests;

pub use model::DATABASE_CHECK_IDS;
pub(crate) use model::{
    Effective, JobMeta, ProxySettings, Runtime, DEFAULT_ENVIRONMENT_KEYS, REPORT_KEY,
};
pub(crate) use routes::routes;
#[cfg(test)]
pub(crate) use routes::start_migration;
#[cfg(test)]
pub(crate) use service::{
    audit_entry, audit_line, export, fail_next_restore_cipher_swap, fail_next_restore_install_key,
    parse_form_target, restore, target_url,
};
pub(crate) use service::{
    busy, configured_mode, copy_database, job_labels, load, log_cache, pending_jobs, prepare,
    report, scrape, team_jobs_busy, Metrics,
};
pub use service::{db_migrate, db_migrate_requested};
#[cfg(all(feature = "test-helpers", not(test)))]
pub(crate) use service::{fail_next_restore_cipher_swap, fail_next_restore_install_key};
