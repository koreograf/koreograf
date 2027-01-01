#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "the API test crate uses fixed fixture indices and long arrange blocks"
)]

mod access_props;
mod admins;
mod auth;
mod backup;
mod cache;
mod catalog;
mod catalogs;
mod checkout_lock;
#[path = "../common/mod.rs"]
mod common;
mod concurrency;
mod credentials;
mod hooks;
mod invariants;
mod inventories;
mod jobs;
mod ldap;
mod mail;
mod overview;
mod projects;
mod retention;
mod route_table;
mod routes;
mod schedules;
mod secret_key;
mod service_accounts;
mod settings;
mod sources;
mod teams;
mod templates;
mod validation_props;
mod web_assets;
mod work;
mod workflows;
mod writer;
