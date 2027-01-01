use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rusqlite::backup::Backup;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_postgres::Client;
use uuid::Uuid;

use crate::backend::Backend;
use crate::cacheinfo::{self, CacheReport};
use crate::config::{
    self, Config, DatabaseConfig, LdapConfig, LlmProvider, PostgresConfig, RunnerMode, SslMode,
    OUTPUT_LINES_MAX, OUTPUT_LINES_MIN,
};
use crate::crypto;
use crate::datalock::lock_data_directory;
use crate::db;
use crate::error::{ApiError, AppResult};
use crate::portable;
use crate::Shared;

use super::model::{
    AuditEntry, CacheGauge, CheckResult, Effective, ImportReport, JobLabels, JobMeta, LlmWrite,
    MigrationStatus, Options, ProxySettings, RestoreSummary, SettingsWrite, TableProgress,
    DATABASE_CHECK_IDS, DEFAULT_ENVIRONMENT_KEYS, REPORT_KEY,
};

const SAVED: &str = "saved";
const SECRET_MARK: &str = "********";
const LDAP_PASSWORD: &str = "ldap_bind_password";
const PROXY_PASSWORD: &str = "proxy_password";
const LLM_API_KEY: &str = "llm_api_key";
const PROXY_ENV: &[&str] = &[
    "http_proxy",
    "https_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "all_proxy",
    "ALL_PROXY",
    "no_proxy",
    "NO_PROXY",
];

impl ProxySettings {
    #[cfg(test)]
    pub fn inherit() -> Self {
        let (mut proxy, _) = proxy_from_env();
        proxy.explicit = false;
        proxy
    }

    pub fn is_set(&self) -> bool {
        !self.url.is_empty()
    }

    pub fn env_pairs(&self) -> Vec<(String, String)> {
        if self.url.is_empty() {
            return Vec::new();
        }
        let value = self.url_with_auth();
        let mut pairs = vec![
            ("http_proxy".into(), value.clone()),
            ("https_proxy".into(), value.clone()),
            ("HTTP_PROXY".into(), value.clone()),
            ("HTTPS_PROXY".into(), value),
        ];
        if !self.no_proxy.is_empty() {
            pairs.push(("no_proxy".into(), self.no_proxy.clone()));
            pairs.push(("NO_PROXY".into(), self.no_proxy.clone()));
        }
        pairs
    }

    /// Pairs for a cleaned job environment. An unsaved install copies the
    /// process proxy through. A saved empty proxy adds nothing.
    pub fn job_pairs(&self) -> Vec<(String, String)> {
        if self.explicit {
            self.env_pairs()
        } else {
            inherited_proxy_env()
        }
    }

    pub fn apply_command(&self, cmd: &mut tokio::process::Command) {
        if !self.explicit {
            return;
        }
        for key in PROXY_ENV {
            cmd.env_remove(*key);
        }
        for (key, value) in self.env_pairs() {
            cmd.env(key, value);
        }
    }

    pub fn apply_reqwest(
        &self,
        builder: reqwest::ClientBuilder,
    ) -> Result<reqwest::ClientBuilder, String> {
        if !self.explicit {
            return Ok(builder);
        }
        if self.url.is_empty() {
            return Ok(builder.no_proxy());
        }
        let mut proxy = reqwest::Proxy::all(&self.url).map_err(|err| format!("Proxy: {err}"))?;
        if !self.username.is_empty() {
            proxy = proxy.basic_auth(&self.username, &self.password);
        }
        if !self.no_proxy.is_empty() {
            proxy = proxy.no_proxy(reqwest::NoProxy::from_string(&self.no_proxy));
        }
        Ok(builder.proxy(proxy))
    }

    fn url_with_auth(&self) -> String {
        let (scheme, rest) = if let Some(rest) = self.url.strip_prefix("https://") {
            ("https://", rest)
        } else if let Some(rest) = self.url.strip_prefix("http://") {
            ("http://", rest)
        } else {
            return self.url.clone();
        };
        if self.username.is_empty() && self.password.is_empty() {
            return self.url.clone();
        }
        format!(
            "{scheme}{}:{}@{rest}",
            encode_userinfo(&self.username),
            encode_userinfo(&self.password)
        )
    }
}

impl Effective {
    /// Active directory, or nothing when the address is empty.
    pub fn directory(&self) -> Option<&LdapConfig> {
        if self.ldap.url.is_empty() {
            None
        } else {
            Some(&self.ldap)
        }
    }

    pub fn default_environment(&self, tool: &str) -> &str {
        match tool {
            "ansible" => &self.default_environment_ansible,
            "opentofu" => &self.default_environment_opentofu,
            "shell" => &self.default_environment_shell,
            _ => "",
        }
    }
}

struct Draft {
    ldap: LdapConfig,
    proxy: ProxySettings,
    runner: RunnerMode,
    job_timeout_secs: u64,
    job_output_lines: u64,
    default_environment_ansible: String,
    default_environment_opentofu: String,
    default_environment_shell: String,
    llm_enabled: bool,
    llm_provider: LlmProvider,
    llm_url: String,
    llm_model: String,
    llm_api_key: String,
}

/// Runner mode for `koreograf doctor`. Reads the saved value when the
/// database exists and falls back to the environment configuration.
pub fn configured_mode(cfg: &crate::Config) -> RunnerMode {
    let path = cfg.data_dir.join("koreograf.db");
    if !path.is_file() {
        return cfg.runner.in_container(cfg.container_image);
    }
    let Ok(conn) = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return cfg.runner.in_container(cfg.container_image);
    };
    conn.query_row(super::store::SETTING, ["runner"], |row| {
        row.get::<_, String>(0)
    })
    .ok()
    .map(|value| parse_runner_stored(&value, cfg.runner).in_container(cfg.container_image))
    .unwrap_or(cfg.runner.in_container(cfg.container_image))
}

pub fn load(state: &Shared) -> AppResult<Effective> {
    let rows = state.store().settings_rows()?;
    if rows.get(SAVED).map(String::as_str) == Some("1") {
        let mut effective = from_saved(state, &rows)?;
        effective.runner = effective.runner.in_container(state.cfg.container_image);
        return Ok(effective);
    }
    let mut effective = from_env(state);
    effective.default_environment_ansible = rows
        .get(DEFAULT_ENVIRONMENT_KEYS[0])
        .cloned()
        .unwrap_or_default();
    effective.default_environment_opentofu = rows
        .get(DEFAULT_ENVIRONMENT_KEYS[1])
        .cloned()
        .unwrap_or_default();
    effective.default_environment_shell = rows
        .get(DEFAULT_ENVIRONMENT_KEYS[2])
        .cloned()
        .unwrap_or_default();
    Ok(effective)
}

pub fn view(state: &Shared) -> AppResult<Effective> {
    load(state)
}

pub fn save(state: &Shared, input: &SettingsWrite) -> AppResult<Effective> {
    if input.reset {
        return reset_saved(state);
    }
    let current = load(state)?;
    let mut draft = validate(input, &current, state.store())?;
    if state.cfg.container_image && draft.runner == RunnerMode::Local {
        tracing::warn!("The container image has no local runner; using docker.");
        draft.runner = RunnerMode::Docker;
    }
    let ldap_secret = encrypt_secret(state, &draft.ldap.bind_password)?;
    let proxy_secret = encrypt_secret(state, &draft.proxy.password)?;
    let llm_secret = encrypt_secret(state, &draft.llm_api_key)?;
    state.store().replace_settings(&settings_pairs(
        &draft,
        ldap_secret,
        proxy_secret,
        llm_secret,
    ))?;
    let mut effective = from_env(state);
    effective.saved = true;
    effective.unsupported_proxy = false;
    effective.ldap = draft.ldap;
    effective.proxy = draft.proxy;
    effective.runner = draft.runner;
    effective.job_timeout_secs = draft.job_timeout_secs;
    effective.job_output_lines = draft.job_output_lines;
    effective.default_environment_ansible = draft.default_environment_ansible;
    effective.default_environment_opentofu = draft.default_environment_opentofu;
    effective.default_environment_shell = draft.default_environment_shell;
    effective.llm_enabled = draft.llm_enabled;
    effective.llm_provider = draft.llm_provider;
    effective.llm_url = draft.llm_url;
    effective.llm_model = draft.llm_model;
    effective.llm_api_key = draft.llm_api_key;
    crate::tls::warn_directory(&effective.ldap);
    Ok(effective)
}

fn reset_saved(state: &Shared) -> AppResult<Effective> {
    let environments = state.store().global_environments()?;
    state
        .store()
        .replace_settings(&reset_settings_rows(&environments))?;
    let effective = load(state)?;
    crate::tls::warn_directory(&effective.ldap);
    Ok(effective)
}

fn settings_pairs(
    draft: &Draft,
    ldap_secret: Option<String>,
    proxy_secret: Option<String>,
    llm_secret: Option<String>,
) -> Vec<(String, String)> {
    let mut pairs = vec![
        (SAVED, "1".to_string()),
        ("ldap_url", draft.ldap.url.clone()),
        ("ldap_mode", draft.ldap.mode.clone()),
        ("ldap_bind_dn", draft.ldap.bind_dn.clone()),
        ("ldap_user_base", draft.ldap.user_base.clone()),
        ("ldap_user_filter", draft.ldap.user_filter.clone()),
        ("ldap_username_attr", draft.ldap.username_attr.clone()),
        ("ldap_group_attr", draft.ldap.group_attr.clone()),
        ("ldap_group_base", draft.ldap.group_base.clone()),
        ("ldap_starttls", flag(draft.ldap.starttls)),
        ("ldap_tls_insecure", flag(draft.ldap.tls_insecure)),
        ("proxy_url", draft.proxy.url.clone()),
        ("proxy_username", draft.proxy.username.clone()),
        ("proxy_no_proxy", draft.proxy.no_proxy.clone()),
        ("runner", draft.runner.as_str().to_string()),
        ("job_timeout_secs", draft.job_timeout_secs.to_string()),
        ("job_output_lines", draft.job_output_lines.to_string()),
        (
            DEFAULT_ENVIRONMENT_KEYS[0],
            draft.default_environment_ansible.clone(),
        ),
        (
            DEFAULT_ENVIRONMENT_KEYS[1],
            draft.default_environment_opentofu.clone(),
        ),
        (
            DEFAULT_ENVIRONMENT_KEYS[2],
            draft.default_environment_shell.clone(),
        ),
        ("llm_enabled", flag(draft.llm_enabled)),
        ("llm_provider", draft.llm_provider.as_str().to_string()),
        ("llm_url", draft.llm_url.clone()),
        ("llm_model", draft.llm_model.clone()),
    ];
    if let Some(secret) = ldap_secret {
        pairs.push((LDAP_PASSWORD, secret));
    }
    if let Some(secret) = proxy_secret {
        pairs.push((PROXY_PASSWORD, secret));
    }
    if let Some(secret) = llm_secret {
        pairs.push((LLM_API_KEY, secret));
    }
    pairs
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect()
}

fn from_env(state: &Shared) -> Effective {
    let (proxy, unsupported_proxy) = proxy_from_env();
    let ldap = state.cfg.ldap.clone().unwrap_or_else(empty_ldap);
    let llm = crate::config::llm_environment();
    let llm_api_key = match &llm.api_key_file {
        Some(path) => std::fs::read_to_string(path)
            .map(|value| value.trim().to_string())
            .unwrap_or_default(),
        None => llm.api_key,
    };
    Effective {
        ldap,
        proxy,
        runner: state.cfg.runner.in_container(state.cfg.container_image),
        job_timeout_secs: state.cfg.job_timeout_secs,
        job_output_lines: state.cfg.job_output_lines,
        default_environment_ansible: String::new(),
        default_environment_opentofu: String::new(),
        default_environment_shell: String::new(),
        llm_enabled: llm.enabled,
        llm_provider: llm.provider,
        llm_url: llm.base_url,
        llm_model: llm.model,
        llm_api_key,
        saved: false,
        unsupported_proxy,
    }
}

fn from_saved(state: &Shared, rows: &HashMap<String, String>) -> AppResult<Effective> {
    let ldap_password = decrypt_secret(state, rows.get(LDAP_PASSWORD))?;
    let proxy_password = decrypt_secret(state, rows.get(PROXY_PASSWORD))?;
    let llm_api_key = decrypt_secret(state, rows.get(LLM_API_KEY))?;
    let ldap = saved_ldap(rows, ldap_password);
    let runner = rows
        .get("runner")
        .map(|value| parse_runner_stored(value, state.cfg.runner))
        .unwrap_or(state.cfg.runner);
    let job_timeout_secs = rows
        .get("job_timeout_secs")
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| (30..=86_400).contains(value))
        .unwrap_or(state.cfg.job_timeout_secs);
    let job_output_lines = rows
        .get("job_output_lines")
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| (OUTPUT_LINES_MIN..=OUTPUT_LINES_MAX).contains(value))
        .unwrap_or(state.cfg.job_output_lines);
    Ok(Effective {
        ldap,
        proxy: ProxySettings {
            url: rows.get("proxy_url").cloned().unwrap_or_default(),
            username: rows.get("proxy_username").cloned().unwrap_or_default(),
            password: proxy_password,
            no_proxy: rows.get("proxy_no_proxy").cloned().unwrap_or_default(),
            explicit: true,
        },
        runner,
        job_timeout_secs,
        job_output_lines,
        default_environment_ansible: rows
            .get(DEFAULT_ENVIRONMENT_KEYS[0])
            .cloned()
            .unwrap_or_default(),
        default_environment_opentofu: rows
            .get(DEFAULT_ENVIRONMENT_KEYS[1])
            .cloned()
            .unwrap_or_default(),
        default_environment_shell: rows
            .get(DEFAULT_ENVIRONMENT_KEYS[2])
            .cloned()
            .unwrap_or_default(),
        llm_enabled: flag_on(rows.get("llm_enabled").map(String::as_str).unwrap_or("")),
        llm_provider: LlmProvider::parse(
            rows.get("llm_provider")
                .map(String::as_str)
                .unwrap_or("openai"),
        ),
        llm_url: rows.get("llm_url").cloned().unwrap_or_default(),
        llm_model: rows.get("llm_model").cloned().unwrap_or_default(),
        llm_api_key,
        saved: true,
        unsupported_proxy: false,
    })
}

fn saved_ldap(rows: &HashMap<String, String>, password: String) -> LdapConfig {
    let mode = rows.get("ldap_mode").map(String::as_str).unwrap_or("ldap");
    let ad = mode.eq_ignore_ascii_case("ad");
    LdapConfig {
        url: rows.get("ldap_url").cloned().unwrap_or_default(),
        mode: if ad { "ad" } else { "ldap" }.into(),
        bind_dn: rows.get("ldap_bind_dn").cloned().unwrap_or_default(),
        bind_password: password,
        user_base: rows.get("ldap_user_base").cloned().unwrap_or_default(),
        user_filter: filled(
            rows.get("ldap_user_filter")
                .map(String::as_str)
                .unwrap_or(""),
            filter_default(ad),
        ),
        username_attr: filled(
            rows.get("ldap_username_attr")
                .map(String::as_str)
                .unwrap_or(""),
            attr_default(ad),
        ),
        group_attr: filled(
            rows.get("ldap_group_attr")
                .map(String::as_str)
                .unwrap_or(""),
            "memberOf",
        ),
        group_base: rows.get("ldap_group_base").cloned().unwrap_or_default(),
        starttls: flag_on(rows.get("ldap_starttls").map(String::as_str).unwrap_or("")),
        tls_insecure: flag_on(
            rows.get("ldap_tls_insecure")
                .map(String::as_str)
                .unwrap_or(""),
        ),
    }
}

fn empty_ldap() -> LdapConfig {
    LdapConfig {
        url: String::new(),
        mode: "ldap".into(),
        bind_dn: String::new(),
        bind_password: String::new(),
        user_base: String::new(),
        user_filter: filter_default(false).into(),
        username_attr: attr_default(false).into(),
        group_attr: "memberOf".into(),
        group_base: String::new(),
        starttls: false,
        tls_insecure: false,
    }
}

fn validate(input: &SettingsWrite, current: &Effective, store: &dyn Backend) -> AppResult<Draft> {
    let ldap = validate_ldap(input, current)?;
    let proxy = validate_proxy(input, current)?;
    let runner = match input.runner.trim() {
        "auto" => RunnerMode::Auto,
        "docker" => RunnerMode::Docker,
        "local" => RunnerMode::Local,
        _ => return Err(ApiError::bad("the_runner_mode_is_invalid")),
    };
    if !(30..=86_400).contains(&input.job_timeout_secs) {
        return Err(ApiError::bad("the_time_limit_must_be_between_30_and"));
    }
    let job_output_lines = if input.job_output_lines == 0 {
        current.job_output_lines
    } else if !(OUTPUT_LINES_MIN..=OUTPUT_LINES_MAX).contains(&input.job_output_lines) {
        return Err(ApiError::bad(
            "the_output_line_limit_must_be_between_100_and",
        ));
    } else {
        input.job_output_lines
    };
    let default_environment_ansible =
        validate_default_environment(store, "ansible", &input.default_environment_ansible)?;
    let default_environment_opentofu =
        validate_default_environment(store, "opentofu", &input.default_environment_opentofu)?;
    let default_environment_shell =
        validate_default_environment(store, "shell", &input.default_environment_shell)?;
    let (llm_enabled, llm_provider, llm_url, llm_model, llm_api_key) =
        validate_llm(input.llm.as_ref(), current)?;
    Ok(Draft {
        ldap,
        proxy,
        runner,
        job_timeout_secs: input.job_timeout_secs,
        job_output_lines,
        default_environment_ansible,
        default_environment_opentofu,
        default_environment_shell,
        llm_enabled,
        llm_provider,
        llm_url,
        llm_model,
        llm_api_key,
    })
}

fn validate_ldap(input: &SettingsWrite, current: &Effective) -> AppResult<LdapConfig> {
    let mode = match input.ldap_mode.trim().to_ascii_lowercase().as_str() {
        "ldap" => "ldap",
        "ad" => "ad",
        "" => "ldap",
        _ => return Err(ApiError::bad("the_ldap_mode_is_invalid")),
    };
    let ad = mode == "ad";
    let url = plain(&input.ldap_url, 400)?;
    if !valid_ldap_url(&url) {
        return Err(ApiError::bad("the_ldap_address_must_be_ldap_or_ldaps"));
    }
    let bind_dn = plain(&input.ldap_bind_dn, 400)?;
    let user_base = plain(&input.ldap_user_base, 400)?;
    let group_base = plain(&input.ldap_group_base, 400)?;
    let user_filter = ldap_filter(&input.ldap_user_filter, ad)?;
    let username_attr = validated_attr(&input.ldap_username_attr, attr_default(ad))?;
    let group_attr = validated_attr(&input.ldap_group_attr, "memberOf")?;
    if !url.is_empty() && (bind_dn.is_empty() || user_base.is_empty()) {
        return Err(ApiError::bad("ldap_is_not_fully_configured"));
    }
    let bind_password = resolve_secret(
        &input.ldap_bind_password,
        input.clear_ldap_password,
        &current.ldap.bind_password,
    )?;
    if !url.is_empty() && !bind_dn.is_empty() && bind_password.is_empty() {
        return Err(ApiError::bad("ldap_is_not_fully_configured"));
    }
    Ok(LdapConfig {
        url,
        mode: mode.to_string(),
        bind_dn,
        bind_password,
        user_base,
        user_filter,
        username_attr,
        group_attr,
        group_base,
        starttls: input.ldap_starttls,
        tls_insecure: input.ldap_tls_insecure,
    })
}

fn ldap_filter(raw: &str, ad: bool) -> AppResult<String> {
    let filter = plain(raw, 400)?;
    if filter.is_empty() {
        return Ok(filter_default(ad).to_string());
    }
    if !filter.contains("{username}") {
        return Err(ApiError::bad("the_ldap_filter_needs_username"));
    }
    if ldap3::parse_filter(&filter).is_err() {
        return Err(ApiError::bad_vars(
            "the_ldap_filter_is_invalid",
            [("field", "ldap_user_filter")],
        ));
    }
    Ok(filter)
}

fn validated_attr(raw: &str, default: &str) -> AppResult<String> {
    let value = plain(raw, 80)?;
    if value.is_empty() {
        return Ok(default.to_string());
    }
    if !valid_attr(&value) {
        return Err(ApiError::bad("the_value_contains_invalid_characters"));
    }
    Ok(value)
}

fn validate_proxy(input: &SettingsWrite, current: &Effective) -> AppResult<ProxySettings> {
    let url = plain(&input.proxy_url, 300)?;
    if url.contains('@') {
        return Err(ApiError::bad("put_the_credentials_in_their_own_fields_not"));
    }
    if !valid_proxy_url(&url) {
        return Err(ApiError::bad("the_proxy_address_must_be_http_or_https"));
    }
    let username = plain(&input.proxy_username, 200)?;
    let no_proxy = plain(&input.proxy_no_proxy, 500)?;
    if !valid_no_proxy(&no_proxy) {
        return Err(ApiError::bad("the_proxy_exceptions_are_invalid"));
    }
    let password = resolve_secret(
        &input.proxy_password,
        input.clear_proxy_password,
        &current.proxy.password,
    )?;
    if !url.is_empty() && username.is_empty() && !password.is_empty() {
        return Err(ApiError::bad("the_proxy_user_is_missing"));
    }
    Ok(ProxySettings {
        url,
        username,
        password,
        no_proxy,
        explicit: true,
    })
}

fn validate_llm(
    input: Option<&LlmWrite>,
    current: &Effective,
) -> AppResult<(bool, LlmProvider, String, String, String)> {
    let Some(input) = input else {
        return Ok((
            current.llm_enabled,
            current.llm_provider,
            current.llm_url.clone(),
            current.llm_model.clone(),
            current.llm_api_key.clone(),
        ));
    };
    let provider = LlmProvider::parse(&input.provider);
    let base_url = plain(&input.base_url, 400)?;
    if !valid_llm_url(&base_url) {
        return Err(ApiError::bad("the_assistant_address_must_be_http_or_https"));
    }
    let model = plain(&input.model, 200)?;
    if input.enabled && base_url.is_empty() {
        return Err(ApiError::bad("the_assistant_address_is_missing"));
    }
    if input.enabled && model.is_empty() {
        return Err(ApiError::bad("the_assistant_model_is_missing"));
    }
    let api_key = resolve_secret(&input.api_key, input.clear_api_key, &current.llm_api_key)?;
    Ok((input.enabled, provider, base_url, model, api_key))
}

fn valid_llm_url(url: &str) -> bool {
    if url.is_empty() {
        return true;
    }
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    matches!(parsed.scheme(), "http" | "https")
        && parsed.host_str().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && !url.chars().any(char::is_control)
}

fn reset_settings_rows(environments: &[db::Environment]) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    for key in DEFAULT_ENVIRONMENT_KEYS {
        let tool = key.trim_start_matches("default_environment_");
        let chosen = crate::seed::seeded_environment_id(tool)
            .and_then(|id| environments.iter().find(|item| item.id == id))
            .filter(|item| crate::runner::environment_fits_tool(tool, &item.tool))
            .or_else(|| {
                environments
                    .iter()
                    .find(|item| crate::runner::environment_fits_tool(tool, &item.tool))
            });
        if let Some(item) = chosen {
            rows.push((key.to_string(), item.id.clone()));
        }
    }
    rows
}

fn validate_default_environment(store: &dyn Backend, tool: &str, raw: &str) -> AppResult<String> {
    let id = raw.trim();
    if id.is_empty() {
        return Ok(String::new());
    }
    let environment = store
        .environment(id)?
        .ok_or_else(|| ApiError::bad("the_default_environment_is_missing"))?;
    if environment.scope != "global" {
        return Err(ApiError::bad("the_default_environment_must_be_global"));
    }
    if !crate::runner::environment_fits_tool(tool, &environment.tool) {
        return Err(ApiError::bad("the_default_environment_is_for_another_tool"));
    }
    Ok(id.to_string())
}

fn resolve_secret(incoming: &str, clear: bool, current: &str) -> AppResult<String> {
    let incoming = incoming.trim();
    if !incoming.is_empty() && incoming != SECRET_MARK {
        if incoming.chars().count() > 1024 {
            return Err(ApiError::bad("the_value_is_too_long"));
        }
        if incoming
            .chars()
            .any(|ch| ch == '\0' || ch == '\n' || ch == '\r')
        {
            return Err(ApiError::bad("the_value_contains_invalid_characters"));
        }
        return Ok(incoming.to_string());
    }
    if incoming == SECRET_MARK && current.is_empty() {
        return Err(ApiError::bad("the_placeholder_is_not_a_password"));
    }
    if clear {
        return Ok(String::new());
    }
    Ok(current.to_string())
}

fn encrypt_secret(state: &Shared, plain: &str) -> AppResult<Option<String>> {
    if plain.is_empty() {
        Ok(None)
    } else {
        Ok(Some(state.encrypt(plain)?))
    }
}

fn decrypt_secret(state: &Shared, raw: Option<&String>) -> AppResult<String> {
    let Some(raw) = raw else {
        return Ok(String::new());
    };
    if raw.is_empty() {
        return Ok(String::new());
    }
    state
        .decrypt(raw)
        .map_err(|_| ApiError::bad("the_saved_setting_cannot_be_read"))
}

fn proxy_from_env() -> (ProxySettings, bool) {
    let raw = first_env(&["https_proxy", "HTTPS_PROXY", "http_proxy", "HTTP_PROXY"]);
    let no_proxy = first_env(&["no_proxy", "NO_PROXY"]).unwrap_or_default();
    let all_proxy = first_env(&["all_proxy", "ALL_PROXY"]);
    match raw.as_deref().and_then(parse_http_proxy) {
        Some((url, username, password)) => (
            ProxySettings {
                url,
                username,
                password,
                no_proxy,
                explicit: false,
            },
            false,
        ),
        None => (
            ProxySettings {
                url: String::new(),
                username: String::new(),
                password: String::new(),
                no_proxy,
                explicit: false,
            },
            raw.is_some() || all_proxy.is_some(),
        ),
    }
}

fn inherited_proxy_env() -> Vec<(String, String)> {
    PROXY_ENV
        .iter()
        .filter_map(|key| {
            std::env::var(key)
                .ok()
                .filter(|value| !value.is_empty())
                .map(|value| ((*key).to_string(), value))
        })
        .collect()
}

fn first_env(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        std::env::var(key)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    })
}

fn parse_http_proxy(raw: &str) -> Option<(String, String, String)> {
    let (scheme, rest) = if let Some(rest) = raw.strip_prefix("https://") {
        ("https://", rest)
    } else {
        ("http://", raw.strip_prefix("http://")?)
    };
    if rest.is_empty() || rest.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return None;
    }
    if let Some((userinfo, host)) = rest.rsplit_once('@') {
        if host.is_empty() {
            return None;
        }
        let (user, pass) = userinfo.split_once(':').unwrap_or((userinfo, ""));
        Some((
            format!("{scheme}{host}"),
            percent_decode(user),
            percent_decode(pass),
        ))
    } else {
        Some((raw.to_string(), String::new(), String::new()))
    }
}

fn valid_ldap_url(url: &str) -> bool {
    if url.is_empty() {
        return true;
    }
    let rest = url
        .strip_prefix("ldap://")
        .or_else(|| url.strip_prefix("ldaps://"));
    let Some(rest) = rest else {
        return false;
    };
    !rest.is_empty()
        && !rest.contains('@')
        && !url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
}

fn valid_proxy_url(url: &str) -> bool {
    if url.is_empty() {
        return true;
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let Some(rest) = rest else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !rest.is_empty()
        && !host.is_empty()
        && !host.starts_with(':')
        && !url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
}

fn valid_no_proxy(value: &str) -> bool {
    value.chars().all(|ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, '.' | ':' | '-' | '_' | '*' | ',' | ' ' | '/')
    })
}

fn valid_attr(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn plain(value: &str, max: usize) -> AppResult<String> {
    let value = value.trim();
    if value.chars().count() > max {
        return Err(ApiError::bad("the_value_is_too_long"));
    }
    if value.chars().any(|ch| ch.is_control()) {
        return Err(ApiError::bad("the_value_contains_invalid_characters"));
    }
    Ok(value.to_string())
}

fn filter_default(ad: bool) -> &'static str {
    if ad {
        "(sAMAccountName={username})"
    } else {
        "(uid={username})"
    }
}

fn attr_default(ad: bool) -> &'static str {
    if ad {
        "sAMAccountName"
    } else {
        "uid"
    }
}

fn filled(value: &str, default: &str) -> String {
    if value.trim().is_empty() {
        default.to_string()
    } else {
        value.to_string()
    }
}

fn flag(value: bool) -> String {
    if value {
        "1".into()
    } else {
        "0".into()
    }
}

fn flag_on(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "ja"
    )
}

fn parse_runner_stored(value: &str, fallback: RunnerMode) -> RunnerMode {
    match value.trim() {
        "auto" => RunnerMode::Auto,
        "docker" => RunnerMode::Docker,
        "local" => RunnerMode::Local,
        _ => fallback,
    }
}

fn encode_userinfo(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%' {
            if let (Some(&high), Some(&low)) = (bytes.get(index + 1), bytes.get(index + 2)) {
                if let Some(decoded) = hex_byte(high, low) {
                    out.push(decoded);
                    index += 3;
                    continue;
                }
            }
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_byte(hi: u8, lo: u8) -> Option<u8> {
    Some((hex_val(hi)? << 4) | hex_val(lo)?)
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

const FORMAT: u32 = 1;
const ENGINE: &str = "sqlite";
pub(super) const MAX_BYTES: u64 = 256 * 1024 * 1024;
pub(super) const MANIFEST: &str = "manifest.json";
pub(super) const DATABASE: &str = "koreograf.db";
pub(super) const SECRET: &str = "secret.key";

const REQUIRED_TABLES: &[&str] = &[
    "users",
    "organizations",
    "teams",
    "credentials",
    "projects",
    "templates",
    "workflows",
    "hooks",
];

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Manifest {
    pub(super) format: u32,
    pub(super) engine: String,
    pub(super) created_at: String,
    pub(super) koreograf: String,
    pub(super) includes: Vec<String>,
    pub(super) omits: Vec<String>,
}

struct TempPath(PathBuf);

fn sidecars(path: &Path) -> Vec<PathBuf> {
    let mut paths = vec![path.to_path_buf()];
    for suffix in ["-wal", "-shm"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        paths.push(PathBuf::from(name));
    }
    paths
}

impl Drop for TempPath {
    fn drop(&mut self) {
        for path in sidecars(&self.0) {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) fn export(state: &Shared, include_tofu_state: bool) -> AppResult<Vec<u8>> {
    let _maintenance = lock_maintenance(state)?;
    let key = read_key(&state.cfg.data_dir)?;
    let snapshot = state
        .cfg
        .data_dir
        .join(format!("backup-{}.db", Uuid::new_v4()));
    let _cleanup = TempPath(snapshot.clone());
    state.store().export_sqlite(&snapshot)?;
    snapshot_zip_from_file(&snapshot, &key, &state.cfg.data_dir, include_tofu_state)
}

const RESTORE_ROLLED_BACK: &str = "the_restore_failed_and_the_previous_state_is_in_place";

struct StagedKey(PathBuf);

impl Drop for StagedKey {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(crate) fn restore(state: &Shared, bytes: &[u8]) -> AppResult<()> {
    let _lock = lock_maintenance(state)?;
    let _mode = RestoreMaintenance::begin(state)?;
    restore_under_maintenance(state, bytes)
}

struct RestoreMaintenance<'a> {
    state: &'a Shared,
}

impl RestoreMaintenance<'_> {
    fn begin(state: &Shared) -> AppResult<RestoreMaintenance<'_>> {
        state.begin_maintenance()?;
        Ok(RestoreMaintenance { state })
    }
}

impl Drop for RestoreMaintenance<'_> {
    fn drop(&mut self) {
        self.state.end_maintenance();
    }
}

fn restore_under_maintenance(state: &Shared, bytes: &[u8]) -> AppResult<()> {
    #[cfg(any(test, feature = "test-helpers"))]
    state.restore_enter_pause.pause();
    let incoming = prepare_incoming(&state.cfg.data_dir, bytes)?;
    let current_key = read_key(&state.cfg.data_dir)?;
    wait_for_inflight_starts(state)?;
    if restore_blocked(state)? {
        return Err(ApiError::bad("backup.still_running"));
    }
    #[cfg(any(test, feature = "test-helpers"))]
    state.restore_pause.pause();
    replace_from_backup(state, &incoming, &current_key)
}

fn wait_for_inflight_starts(state: &Shared) -> AppResult<()> {
    let _starts = state
        .cache
        .lock()
        .map_err(|_| ApiError::Internal("cache lock is damaged".into()))?;
    Ok(())
}

fn restore_blocked(state: &Shared) -> AppResult<bool> {
    if state.store().busy()? {
        return Ok(true);
    }
    let procs = state
        .procs
        .lock()
        .map_err(|_| ApiError::Internal("job state is damaged".into()))?;
    Ok(!procs.is_empty())
}

fn replace_from_backup(state: &Shared, incoming: &Incoming, current_key: &[u8]) -> AppResult<()> {
    let snapshot = state
        .cfg
        .data_dir
        .join(format!("backup-{}.db", Uuid::new_v4()));
    let _cleanup = TempPath(snapshot.clone());
    state.store().export_sqlite(&snapshot)?;
    let previous = snapshot_zip_from_file(&snapshot, current_key, &state.cfg.data_dir, false)?;
    write_private(&state.cfg.data_dir.join("restore-previous.zip"), &previous)?;
    apply_restore(state, incoming, &snapshot, current_key)
}

fn apply_restore(
    state: &Shared,
    incoming: &Incoming,
    snapshot: &Path,
    current_key: &[u8],
) -> AppResult<()> {
    let staged = crypto::stage_key(&state.cfg.data_dir, &incoming.key)?;
    let _staged = StagedKey(staged.clone());
    replace_database(state, incoming, snapshot)?;
    if let Err(err) = finish_key_swap(state, incoming, &staged) {
        return fail_after_swap(state, snapshot, current_key, err);
    }
    restore_included_state(state, incoming)?;
    tracing::info!("backup restored");
    Ok(())
}

fn replace_database(state: &Shared, incoming: &Incoming, snapshot: &Path) -> AppResult<()> {
    if let Err(err) = state.store().restore_sqlite(&incoming.path) {
        if state.engine() == "sqlite" {
            if let Err(rollback) = state.store().restore_sqlite(snapshot) {
                tracing::error!(
                    error = %rollback,
                    "backup rollback failed"
                );
            }
        }
        return Err(err);
    }
    Ok(())
}

fn finish_key_swap(state: &Shared, incoming: &Incoming, staged: &Path) -> AppResult<()> {
    fail_restore_step(state, RestoreFail::InstallKey)?;
    crypto::commit_staged_key(&state.cfg.data_dir, staged)?;
    let cipher = crypto::cipher_from_raw(&incoming.key)?;
    fail_restore_step(state, RestoreFail::ReplaceCipher)?;
    state.replace_cipher(cipher)
}

fn restore_included_state(state: &Shared, incoming: &Incoming) -> AppResult<()> {
    if incoming
        .includes
        .iter()
        .any(|item| item == "opentofu_state")
    {
        clear_state_dirs(&state.cfg.data_dir)?;
        write_extra_files(&state.cfg.data_dir, &incoming.files)?;
    }
    Ok(())
}

fn fail_after_swap(
    state: &Shared,
    snapshot: &Path,
    current_key: &[u8],
    err: ApiError,
) -> AppResult<()> {
    tracing::error!(
        error = %err,
        "backup restore failed after the database swap"
    );
    if rollback_restore(state, snapshot, current_key) {
        Err(ApiError::bad(RESTORE_ROLLED_BACK))
    } else {
        Err(ApiError::Internal(
            "backup restore failed and the previous state could not be restored".into(),
        ))
    }
}

fn rollback_restore(state: &Shared, snapshot: &Path, current_key: &[u8]) -> bool {
    let mut ok = true;
    if let Err(rollback) = state.store().restore_sqlite(snapshot) {
        tracing::error!(
            error = %rollback,
            "backup rollback failed"
        );
        ok = false;
    }
    if let Err(rollback) = restore_previous_key(state, current_key) {
        tracing::error!(
            error = %rollback,
            "key rollback failed"
        );
        ok = false;
    }
    ok
}

fn restore_previous_key(state: &Shared, current_key: &[u8]) -> AppResult<()> {
    let staged = crypto::stage_key(&state.cfg.data_dir, current_key)?;
    let _staged = StagedKey(staged.clone());
    crypto::commit_staged_key(&state.cfg.data_dir, &staged)?;
    let cipher = crypto::cipher_from_raw(current_key)?;
    state.replace_cipher(cipher)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RestoreFail {
    InstallKey,
    ReplaceCipher,
}

#[cfg(not(any(test, feature = "test-helpers")))]
fn fail_restore_step(_state: &Shared, _step: RestoreFail) -> AppResult<()> {
    Ok(())
}

#[cfg(any(test, feature = "test-helpers"))]
mod restore_inject {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{LazyLock, Mutex};

    use super::RestoreFail;

    static FAILS: LazyLock<Mutex<HashMap<PathBuf, RestoreFail>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    pub(super) fn set(data_dir: &Path, step: RestoreFail) {
        if let Ok(mut fails) = FAILS.lock() {
            fails.insert(data_dir.to_path_buf(), step);
        }
    }

    pub(super) fn take_if(data_dir: &Path, step: RestoreFail) -> bool {
        let Ok(mut fails) = FAILS.lock() else {
            return false;
        };
        if fails.get(data_dir) == Some(&step) {
            fails.remove(data_dir);
            true
        } else {
            false
        }
    }
}

#[cfg(any(test, feature = "test-helpers"))]
fn fail_restore_step(state: &Shared, step: RestoreFail) -> AppResult<()> {
    if restore_inject::take_if(&state.cfg.data_dir, step) {
        return Err(ApiError::Internal("injected restore failure".into()));
    }
    Ok(())
}

#[cfg(any(test, feature = "test-helpers"))]
pub(crate) fn fail_next_restore_install_key(data_dir: &Path) {
    restore_inject::set(data_dir, RestoreFail::InstallKey);
}

#[cfg(any(test, feature = "test-helpers"))]
pub(crate) fn fail_next_restore_cipher_swap(data_dir: &Path) {
    restore_inject::set(data_dir, RestoreFail::ReplaceCipher);
}

pub(crate) fn restore_startup(
    data_dir: &Path,
    bytes: &[u8],
    container_image: bool,
) -> AppResult<RestoreSummary> {
    let target = data_dir.join(DATABASE);
    if target.exists() {
        return Err(ApiError::bad("the_data_directory_is_not_empty"));
    }
    fs::create_dir_all(data_dir).map_err(|err| ApiError::Internal(err.to_string()))?;
    let staging = new_staging(data_dir, ".restore");
    fs::create_dir_all(&staging).map_err(|err| ApiError::Internal(err.to_string()))?;
    let result = restore_startup_into(&staging, bytes).and_then(|summary| {
        promote(&staging, data_dir)?;
        Ok(summary)
    });
    match result {
        Ok(summary) => {
            let _ = fs::remove_dir_all(&staging);
            own_imported(data_dir, container_image);
            Ok(summary)
        }
        Err(err) => {
            let _ = fs::remove_dir_all(&staging);
            Err(err)
        }
    }
}

fn restore_startup_into(staging: &Path, bytes: &[u8]) -> AppResult<RestoreSummary> {
    let incoming = prepare_incoming(staging, bytes)?;
    let target = staging.join(DATABASE);
    if target.exists() {
        return Err(ApiError::bad("the_data_directory_is_not_empty"));
    }
    fs::rename(&incoming.path, &target).map_err(|err| ApiError::Internal(err.to_string()))?;
    crypto::install_key(staging, &incoming.key)?;
    write_extra_files(staging, &incoming.files)?;
    Ok(RestoreSummary {
        koreograf: incoming.koreograf.clone(),
        includes: incoming.includes.clone(),
    })
}

pub(crate) fn new_staging(data_dir: &Path, prefix: &str) -> PathBuf {
    data_dir.join(format!("{prefix}-{}", Uuid::new_v4()))
}

pub(crate) fn remove_stale_staging(data_dir: &Path) {
    let _ = fs::remove_file(crypto::staged_key_path(data_dir));
    let Ok(entries) = fs::read_dir(data_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(".import-") && !name.starts_with(".restore-") {
            continue;
        }
        let path = entry.path();
        if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            let _ = fs::remove_dir_all(path);
        }
    }
}

pub(crate) fn promote(staging: &Path, data_dir: &Path) -> AppResult<()> {
    let mut moved = Vec::new();
    let entries = fs::read_dir(staging).map_err(|err| ApiError::Internal(err.to_string()))?;
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| {
        let name = entry.file_name();
        (name.to_str() == Some(DATABASE), name)
    });
    for entry in entries {
        let target = data_dir.join(entry.file_name());
        if fs::symlink_metadata(&target).is_ok() {
            remove_moved(&moved);
            return Err(ApiError::Internal(format!(
                "{} already exists",
                target.display()
            )));
        }
        if let Err(err) = fs::rename(entry.path(), &target) {
            remove_moved(&moved);
            return Err(ApiError::Internal(err.to_string()));
        }
        moved.push(target);
    }
    Ok(())
}

fn remove_moved(paths: &[PathBuf]) {
    for path in paths.iter().rev() {
        if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
            let _ = fs::remove_dir_all(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

fn lock_maintenance(state: &Shared) -> AppResult<std::sync::MutexGuard<'_, ()>> {
    state
        .maintenance
        .lock()
        .map_err(|_| ApiError::Internal("backup lock is damaged".into()))
}

fn read_key(data_dir: &Path) -> AppResult<Vec<u8>> {
    let key = fs::read(data_dir.join(SECRET))
        .map_err(|_| ApiError::Internal("secret.key is missing".into()))?;
    crypto::parse_key(&key)?;
    Ok(key)
}

fn prepare_incoming(data_dir: &Path, bytes: &[u8]) -> AppResult<Incoming> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_BYTES {
        return Err(ApiError::bad("the_backup_is_empty_or_too_large"));
    }
    let entries = unpack(bytes)?;
    let manifest = entry(&entries, MANIFEST, "the_backup_cannot_be_read")?;
    let manifest: Manifest = serde_json::from_slice(manifest)
        .map_err(|_| ApiError::bad("the_backup_has_an_unknown_format"))?;
    if manifest.format != FORMAT || manifest.engine != ENGINE {
        return Err(ApiError::bad("the_backup_has_an_unknown_format"));
    }
    let database = entry(
        &entries,
        DATABASE,
        "the_backup_does_not_contain_a_koreograf_database",
    )?
    .to_vec();
    let key = entry(&entries, SECRET, "the_backup_does_not_contain_a_key")?.to_vec();
    crypto::parse_key(&key)?;
    let mut files = Vec::new();
    for (name, bytes) in &entries {
        if name == MANIFEST || name == DATABASE || name == SECRET {
            continue;
        }
        if state_file_parts(name).is_none() {
            return Err(ApiError::bad("the_backup_cannot_be_read"));
        }
        files.push((name.clone(), bytes.clone()));
    }
    let path = data_dir.join(format!("restore-{}.db", Uuid::new_v4()));
    fs::write(&path, database).map_err(|err| ApiError::Internal(err.to_string()))?;
    let incoming = Incoming {
        path,
        key,
        files,
        koreograf: manifest.koreograf,
        includes: manifest.includes,
    };
    let conn = Connection::open(&incoming.path)
        .map_err(|_| ApiError::bad("the_database_in_the_backup_is_damaged"))?;
    checked_database(&conn)?;
    let version = db::schema_version(&conn)
        .map_err(|_| ApiError::bad("the_database_in_the_backup_is_damaged"))?;
    if version > db::SCHEMA_VERSION {
        return Err(ApiError::bad("the_backup_is_from_a_newer_koreograf"));
    }
    drop(conn);
    let conn = db::open(&incoming.path)?;
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    Ok(incoming)
}

struct Incoming {
    path: PathBuf,
    key: Vec<u8>,
    files: Vec<(String, Vec<u8>)>,
    koreograf: String,
    includes: Vec<String>,
}

impl Drop for Incoming {
    fn drop(&mut self) {
        for path in sidecars(&self.path) {
            let _ = fs::remove_file(path);
        }
    }
}

fn entry<'a>(entries: &'a [(String, Vec<u8>)], name: &str, missing: &str) -> AppResult<&'a [u8]> {
    entries
        .iter()
        .find(|(item, _)| item == name)
        .map(|(_, bytes)| bytes.as_slice())
        .ok_or_else(|| ApiError::bad(missing))
}

fn snapshot_zip_from_file(
    path: &Path,
    key: &[u8],
    data_dir: &Path,
    include_tofu_state: bool,
) -> AppResult<Vec<u8>> {
    let database = fs::read(path).map_err(|err| ApiError::Internal(err.to_string()))?;
    if database.is_empty() || database.len() as u64 > MAX_BYTES {
        return Err(ApiError::bad("the_backup_is_empty_or_too_large"));
    }
    let mut includes = vec!["database".into(), "secret_key".into()];
    let mut omits = vec!["checkouts".into(), "job_workdirs".into()];
    let extras = if include_tofu_state {
        includes.push("opentofu_state".into());
        collect_tofu_state(data_dir)?
    } else {
        omits.push("cache".into());
        Vec::new()
    };
    let manifest = Manifest {
        format: FORMAT,
        engine: ENGINE.into(),
        created_at: db::now(),
        koreograf: env!("CARGO_PKG_VERSION").into(),
        includes,
        omits,
    };
    let manifest =
        serde_json::to_vec_pretty(&manifest).map_err(|err| ApiError::Internal(err.to_string()))?;
    let mut files: Vec<(&str, &[u8])> = vec![
        (MANIFEST, manifest.as_slice()),
        (DATABASE, database.as_slice()),
        (SECRET, key),
    ];
    for (name, bytes) in &extras {
        files.push((name.as_str(), bytes.as_slice()));
    }
    let total: u64 = files.iter().map(|(_, bytes)| bytes.len() as u64).sum();
    if total > MAX_BYTES {
        return Err(ApiError::bad("the_backup_is_empty_or_too_large"));
    }
    let packed = pack(&files)?;
    if packed.len() as u64 > MAX_BYTES {
        return Err(ApiError::bad("the_backup_is_empty_or_too_large"));
    }
    Ok(packed)
}

fn collect_tofu_state(data_dir: &Path) -> AppResult<Vec<(String, Vec<u8>)>> {
    let cache = data_dir.join("cache");
    let mut out = Vec::new();
    let mut total = 0u64;
    let Ok(teams) = fs::read_dir(&cache) else {
        return Ok(out);
    };
    let mut teams: Vec<_> = teams.filter_map(Result::ok).collect();
    teams.sort_by_key(|entry| entry.file_name());
    for team in teams {
        let name = team.file_name().to_string_lossy().to_string();
        if !safe_component(&name) {
            continue;
        }
        let state = team.path().join("tofu-state");
        if !fs::symlink_metadata(&state).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        collect_files(
            &state,
            &format!("cache/{name}/tofu-state"),
            &mut out,
            &mut total,
        )?;
    }
    Ok(out)
}

const MAX_TREE_DEPTH: usize = 128;
const MAX_TREE_ENTRIES: usize = 100_000;

fn collect_files(
    dir: &Path,
    prefix: &str,
    out: &mut Vec<(String, Vec<u8>)>,
    total: &mut u64,
) -> AppResult<()> {
    let mut entries = 0usize;
    let mut pending = vec![(dir.to_path_buf(), prefix.to_string(), 0usize)];
    while let Some((dir, prefix, depth)) = pending.pop() {
        if depth > MAX_TREE_DEPTH {
            return Err(ApiError::bad("the_backup_tree_is_too_deep"));
        }
        let listing = fs::read_dir(&dir).map_err(|err| ApiError::Internal(err.to_string()))?;
        let mut listing: Vec<_> = listing.filter_map(Result::ok).collect();
        listing.sort_by_key(|entry| entry.file_name());
        for entry in listing {
            entries += 1;
            if entries > MAX_TREE_ENTRIES {
                return Err(ApiError::bad("the_backup_tree_has_too_many_entries"));
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if !safe_component(&name) {
                continue;
            }
            let metadata = entry
                .metadata()
                .map_err(|err| ApiError::Internal(err.to_string()))?;
            if metadata.file_type().is_symlink() {
                continue;
            }
            let child = entry.path();
            if metadata.is_dir() {
                pending.push((child, format!("{prefix}/{name}"), depth + 1));
            } else if metadata.is_file() {
                if metadata.len() > MAX_BYTES {
                    return Err(ApiError::bad("the_backup_is_empty_or_too_large"));
                }
                let bytes = fs::read(&child).map_err(|err| ApiError::Internal(err.to_string()))?;
                *total = total.saturating_add(bytes.len() as u64);
                if *total > MAX_BYTES {
                    return Err(ApiError::bad("the_backup_is_empty_or_too_large"));
                }
                out.push((format!("{prefix}/{name}"), bytes));
            }
        }
    }
    Ok(())
}

fn safe_component(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

fn safe_relative(name: &str) -> bool {
    let path = Path::new(name);
    !name.is_empty()
        && !name.contains(['\\', '\0'])
        && !path.is_absolute()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

pub(super) fn write_extra_files(data_dir: &Path, files: &[(String, Vec<u8>)]) -> AppResult<()> {
    for (name, bytes) in files {
        let parts =
            state_file_parts(name).ok_or_else(|| ApiError::bad("the_backup_cannot_be_read"))?;
        let team = parts
            .get(1)
            .copied()
            .ok_or_else(|| ApiError::bad("the_backup_cannot_be_read"))?;
        let Some(file) = parts.last().copied() else {
            return Err(ApiError::bad("the_backup_cannot_be_read"));
        };
        let mut dir = ensure_dir(data_dir, "cache")?;
        dir = ensure_dir(&dir, team)?;
        dir = ensure_dir(&dir, "tofu-state")?;
        for part in parts.get(3..parts.len() - 1).unwrap_or_default() {
            dir = ensure_dir(&dir, part)?;
        }
        let target = dir.join(file);
        match fs::symlink_metadata(&target) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(ApiError::bad("the_backup_cannot_be_read")),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(ApiError::Internal(err.to_string())),
        }
        write_private(&target, bytes)?;
    }
    Ok(())
}

fn clear_state_dirs(data_dir: &Path) -> AppResult<()> {
    let cache = data_dir.join("cache");
    match fs::symlink_metadata(&cache) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(ApiError::Internal(err.to_string())),
    }
    let teams = fs::read_dir(&cache).map_err(|err| ApiError::Internal(err.to_string()))?;
    for team in teams.filter_map(Result::ok) {
        let state = team.path().join("tofu-state");
        match fs::symlink_metadata(&state) {
            Ok(meta) if meta.is_dir() => {
                fs::remove_dir_all(&state).map_err(|err| ApiError::Internal(err.to_string()))?;
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(ApiError::Internal(err.to_string())),
        }
    }
    Ok(())
}

fn state_file_parts(name: &str) -> Option<Vec<&str>> {
    if !safe_relative(name) {
        return None;
    }
    let parts: Vec<&str> = name.split('/').collect();
    if parts.len() < 4
        || parts.first().copied() != Some("cache")
        || parts.get(2).copied() != Some("tofu-state")
        || !parts.iter().all(|part| safe_component(part))
    {
        return None;
    }
    Some(parts)
}

fn ensure_dir(parent: &Path, name: &str) -> AppResult<PathBuf> {
    let path = parent.join(name);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_dir() => Ok(path),
        Ok(_) => Err(ApiError::bad("the_backup_cannot_be_read")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&path).map_err(|err| ApiError::Internal(err.to_string()))?;
            Ok(path)
        }
        Err(err) => Err(ApiError::Internal(err.to_string())),
    }
}

pub(crate) fn own_imported(data_dir: &Path, container_image: bool) {
    {
        use nix::unistd::Uid;
        if !container_image || !Uid::effective().is_root() {
            return;
        }
        let _ = crate::entrypoint::own_tree(data_dir, 10001, 10001);
    }
}

pub(crate) fn pending_jobs(c: &Connection) -> AppResult<i64> {
    Ok(c.query_row(
        crate::features::jobs::store::JOBS_BY_STATUS,
        [crate::features::jobs::store::PENDING],
        |row| row.get(0),
    )?)
}

pub(crate) fn team_jobs_busy(c: &Connection, team_id: &str) -> AppResult<bool> {
    let count: i64 = c.query_row(
        crate::features::jobs::store::TEAM_JOBS_BUSY,
        [team_id],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

pub(crate) fn busy(c: &Connection) -> AppResult<bool> {
    let jobs: i64 = c.query_row(
        "SELECT COUNT(*) FROM jobs WHERE status IN ('pending', 'running')",
        [],
        |row| row.get(0),
    )?;
    let flows: i64 = c.query_row(
        "SELECT COUNT(*) FROM workflow_jobs WHERE status IN ('pending', 'running')",
        [],
        |row| row.get(0),
    )?;
    Ok(jobs > 0 || flows > 0)
}

fn checked_database(c: &Connection) -> AppResult<()> {
    let status: String = c
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|_| ApiError::bad("the_database_in_the_backup_is_damaged"))?;
    if status != "ok" {
        return Err(ApiError::bad("the_database_in_the_backup_is_damaged"));
    }
    for table in REQUIRED_TABLES {
        let present = has_table(c, table)
            .map_err(|_| ApiError::bad("the_database_in_the_backup_is_damaged"))?;
        if !present {
            return Err(ApiError::bad(
                "the_backup_does_not_contain_a_koreograf_database",
            ));
        }
    }
    Ok(())
}

pub(super) fn has_table(c: &Connection, name: &str) -> AppResult<bool> {
    let found: Option<i64> = c
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

pub(crate) fn copy_database(from: &Connection, to: &mut Connection) -> AppResult<()> {
    let backup = Backup::new(from, to)?;
    for _ in 0..20_000 {
        match backup.step(64)? {
            rusqlite::backup::StepResult::Done => return Ok(()),
            rusqlite::backup::StepResult::More => {}
            rusqlite::backup::StepResult::Busy | rusqlite::backup::StepResult::Locked => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    Err(ApiError::Internal("database copy did not finish".into()))
}

pub(super) fn pack(files: &[(&str, &[u8])]) -> AppResult<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in files {
            writer
                .start_file(*name, options)
                .map_err(|_| ApiError::Internal("backup cannot be written".into()))?;
            writer
                .write_all(bytes)
                .map_err(|_| ApiError::Internal("backup cannot be written".into()))?;
        }
        writer
            .finish()
            .map_err(|_| ApiError::Internal("backup cannot be written".into()))?;
    }
    Ok(cursor.into_inner())
}

pub(super) fn unpack(bytes: &[u8]) -> AppResult<Vec<(String, Vec<u8>)>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| ApiError::bad("the_backup_cannot_be_read"))?;
    if archive.is_empty() || archive.len() > 10_000 {
        return Err(ApiError::bad("the_backup_cannot_be_read"));
    }
    let mut out = Vec::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let file = archive
            .by_index(index)
            .map_err(|_| ApiError::bad("the_backup_cannot_be_read"))?;
        if file.is_symlink() {
            return Err(ApiError::bad("the_backup_cannot_be_read"));
        }
        if !file.is_file() {
            continue;
        }
        let Some(name) = file.enclosed_name() else {
            return Err(ApiError::bad("the_backup_cannot_be_read"));
        };
        let name = name.to_string_lossy().replace('\\', "/");
        if name.contains("..") || file.size() > MAX_BYTES {
            return Err(ApiError::bad("the_backup_cannot_be_read"));
        }
        let mut buf = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|_| ApiError::bad("the_backup_cannot_be_read"))?;
        if buf.len() as u64 > MAX_BYTES {
            return Err(ApiError::bad("the_backup_is_empty_or_too_large"));
        }
        total = total.saturating_add(buf.len() as u64);
        if total > MAX_BYTES {
            return Err(ApiError::bad("the_backup_is_empty_or_too_large"));
        }
        out.push((name, buf));
    }
    Ok(out)
}

fn write_private(path: &Path, bytes: &[u8]) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| ApiError::Internal(err.to_string()))?;
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .map_err(|err| ApiError::Internal(err.to_string()))?;
    file.write_all(bytes)
        .map_err(|err| ApiError::Internal(err.to_string()))?;
    Ok(())
}

const PATH_MAP_KEY: &str = "import_path_map";

impl Options {
    fn from_env() -> anyhow::Result<Self> {
        Ok(Self {
            restore_from: env_path("KOREOGRAF_RESTORE_FROM"),
            import_from: env_path("KOREOGRAF_IMPORT_FROM"),
            path_map: parse_path_map(&env_string("KOREOGRAF_PATH_MAP"))?,
            copy_cache: env_flag("KOREOGRAF_IMPORT_CACHE"),
        })
    }
}

pub(crate) fn prepare(cfg: &Config) -> anyhow::Result<()> {
    let options = Options::from_env()?;
    prepare_with(cfg, &options)
}

pub(crate) fn prepare_with(cfg: &Config, options: &Options) -> anyhow::Result<()> {
    fs::create_dir_all(&cfg.data_dir)?;
    let data_dir = std::path::absolute(&cfg.data_dir)?;
    remove_stale_staging(&data_dir);
    restore_at_startup(cfg, options, &data_dir)?;
    import_at_startup(cfg, options, &data_dir)?;
    Ok(())
}

fn restore_at_startup(cfg: &Config, options: &Options, data_dir: &Path) -> anyhow::Result<()> {
    let Some(file) = &options.restore_from else {
        return Ok(());
    };
    if !is_empty(data_dir) {
        tracing::warn!(
            file = %file.display(),
            "KOREOGRAF_RESTORE_FROM is ignored because the data directory already holds data"
        );
        return Ok(());
    }
    let bytes = fs::read(file).map_err(|err| {
        anyhow::anyhow!("The restore file {} cannot be read: {err}", file.display())
    })?;
    let summary = restore_startup(data_dir, &bytes, cfg.container_image).map_err(|err| {
        anyhow::anyhow!("Restore from {} failed: {}", file.display(), describe(&err))
    })?;
    tracing::info!(
        file = %file.display(),
        koreograf = %summary.koreograf,
        includes = %summary.includes.join(","),
        "restored the installation from the startup backup"
    );
    mark_applied(file);
    Ok(())
}

fn import_at_startup(cfg: &Config, options: &Options, data_dir: &Path) -> anyhow::Result<()> {
    let Some(source) = &options.import_from else {
        return Ok(());
    };
    if !is_empty(data_dir) {
        tracing::warn!(
            directory = %source.display(),
            "KOREOGRAF_IMPORT_FROM is ignored because the data directory already holds data"
        );
        return Ok(());
    }
    let report = import_directory(cfg, source, options)?;
    for path in &report.missing_paths {
        tracing::warn!(
            path = %path,
            "an imported path does not exist in this container; it needs a mount or a change"
        );
    }
    tracing::info!(
        directory = %source.display(),
        missing_paths = report.missing_paths.len(),
        tofu_files = report.tofu_files,
        path_map = report.path_map.len(),
        "imported the existing data directory"
    );
    Ok(())
}

pub(crate) fn import_directory(
    cfg: &Config,
    source: &Path,
    options: &Options,
) -> anyhow::Result<ImportReport> {
    let metadata = fs::symlink_metadata(source).map_err(|err| {
        anyhow::anyhow!(
            "The import directory {} cannot be read: {err}",
            source.display()
        )
    })?;
    if !metadata.is_dir() {
        return Err(anyhow::anyhow!(
            "KOREOGRAF_IMPORT_FROM must be a directory, but {} is not",
            source.display()
        ));
    }
    let source_db = source.join(DATABASE);
    required_file(&source_db, "database")?;
    let source_key = source.join(SECRET);
    required_file(&source_key, "secret.key")?;
    let key = fs::read(&source_key)?;
    crypto::parse_key(&key).map_err(|_| {
        anyhow::anyhow!(
            "The key in {} is not a valid Koreograf key",
            source_key.display()
        )
    })?;

    fs::create_dir_all(&cfg.data_dir)?;
    let dest_db = cfg.data_dir.join(DATABASE);
    if dest_db.exists() {
        return Err(anyhow::anyhow!(
            "The data directory already contains a database; nothing was imported"
        ));
    }
    let source_conn = open_source_database(&source_db)?;
    source_conn.busy_timeout(Duration::from_secs(5))?;
    let version = db::schema_version(&source_conn)?;
    if version > db::SCHEMA_VERSION {
        return Err(anyhow::anyhow!(
            "The database {} uses schema {version}, but this build supports {}. Upgrade Koreograf before importing.",
            source_db.display(),
            db::SCHEMA_VERSION
        ));
    }
    let staging = new_staging(&cfg.data_dir, ".import");
    fs::create_dir_all(&staging)?;
    let result = import_into(&staging, &source_conn, source, cfg, &key, options);
    match result {
        Ok(report) => {
            if let Err(err) = promote(&staging, &cfg.data_dir) {
                let _ = fs::remove_dir_all(&staging);
                return Err(err.into());
            }
            let _ = fs::remove_dir_all(&staging);
            own_imported(&cfg.data_dir, cfg.container_image);
            Ok(report)
        }
        Err(err) => {
            let _ = fs::remove_dir_all(&staging);
            Err(err)
        }
    }
}

fn import_into(
    staging: &Path,
    source_conn: &Connection,
    source: &Path,
    cfg: &Config,
    key: &[u8],
    options: &Options,
) -> anyhow::Result<ImportReport> {
    let dest_db = staging.join(DATABASE);
    let mut dest_conn = Connection::open(&dest_db)?;
    dest_conn.busy_timeout(Duration::from_secs(5))?;
    copy_database(source_conn, &mut dest_conn)?;
    db::ensure_schema(&dest_conn)?;
    crypto::install_key(staging, key)?;
    let mapped = apply_path_map(&dest_conn, &options.path_map)?;
    if mapped == 0 && !options.path_map.is_empty() {
        tracing::warn!("KOREOGRAF_PATH_MAP is already recorded and was not applied again");
    }
    let tofu_files = copy_state(source, staging, options.copy_cache)?;
    let missing_paths = missing_paths(&dest_conn, cfg)?;
    let report = json!({
        "imported_at": db::now(),
        "source": source.display().to_string(),
        "koreograf": env!("CARGO_PKG_VERSION"),
        "schema": db::SCHEMA_VERSION,
        "path_map": options.path_map.iter().map(pair_text).collect::<Vec<_>>(),
        "copy_cache": options.copy_cache,
        "tofu_files": tofu_files,
        "missing_paths": missing_paths,
    });
    set_setting(
        &dest_conn,
        REPORT_KEY,
        &serde_json::to_string(&report).map_err(|err| ApiError::Internal(err.to_string()))?,
    )?;
    drop(dest_conn);
    Ok(ImportReport {
        missing_paths,
        tofu_files,
        path_map: options.path_map.iter().map(pair_text).collect(),
    })
}

fn open_source_database(source_db: &Path) -> anyhow::Result<Connection> {
    let mut wal = source_db.as_os_str().to_os_string();
    wal.push("-wal");
    let wal = PathBuf::from(wal);
    let conn = if wal.is_file() {
        Connection::open_with_flags(
            source_db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    } else {
        Connection::open_with_flags(
            read_only_uri(source_db),
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_URI,
        )
    };
    conn.map_err(|err| {
        anyhow::anyhow!(
            "The database {} cannot be opened read-only: {err}",
            source_db.display()
        )
    })
}

fn read_only_uri(path: &Path) -> String {
    let mut uri = String::from("file:");
    for byte in path.to_string_lossy().bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                uri.push(byte as char);
            }
            _ => {
                uri.push('%');
                uri.push_str(&format!("{byte:02X}"));
            }
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    uri
}

pub(crate) fn report(db: &Connection) -> AppResult<Option<Value>> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [REPORT_KEY],
            |row| row.get(0),
        )
        .optional()?;
    Ok(raw.and_then(|text| serde_json::from_str(&text).ok()))
}

fn required_file(path: &Path, label: &str) -> anyhow::Result<()> {
    let metadata = fs::symlink_metadata(path).map_err(|err| {
        anyhow::anyhow!(
            "The import directory is missing {label} ({}): {err}",
            path.display()
        )
    })?;
    if !metadata.is_file() {
        return Err(anyhow::anyhow!(
            "The import directory has no {label} file at {}",
            path.display()
        ));
    }
    Ok(())
}

fn is_empty(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(true)
}

fn mark_applied(path: &Path) {
    let marker = PathBuf::from(format!("{}.applied", path.display()));
    match fs::rename(path, &marker) {
        Ok(()) => tracing::info!(
            marker = %marker.display(),
            "the startup restore marker was renamed"
        ),
        Err(err) => tracing::warn!(
            marker = %marker.display(),
            error = %err,
            "the startup restore marker could not be renamed"
        ),
    }
}

fn copy_state(source: &Path, data_dir: &Path, copy_cache: bool) -> anyhow::Result<usize> {
    let cache = source.join("cache");
    if !cache.is_dir() {
        return Ok(0);
    }
    if copy_cache {
        return copy_tree(&cache, &data_dir.join("cache"));
    }
    let mut copied = 0;
    for team in fs::read_dir(&cache)? {
        let team = team?;
        let name = team.file_name().to_string_lossy().to_string();
        if name.is_empty() || name.contains(['/', '\\', '\0']) {
            continue;
        }
        let state = team.path().join("tofu-state");
        if !fs::symlink_metadata(&state).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        let dest = data_dir.join("cache").join(&name).join("tofu-state");
        copied += copy_tree(&state, &dest)?;
    }
    Ok(copied)
}

fn copy_tree(source: &Path, dest: &Path) -> anyhow::Result<usize> {
    let mut copied = 0;
    let mut entries = 0usize;
    let mut pending = vec![(source.to_path_buf(), dest.to_path_buf(), 0usize)];
    while let Some((source, dest, depth)) = pending.pop() {
        if depth > MAX_TREE_DEPTH {
            anyhow::bail!("The backup tree is deeper than {MAX_TREE_DEPTH} levels.");
        }
        fs::create_dir_all(&dest)?;
        for entry in fs::read_dir(&source)? {
            let entry = entry?;
            entries += 1;
            if entries > MAX_TREE_ENTRIES {
                anyhow::bail!("The backup tree has more than {MAX_TREE_ENTRIES} entries.");
            }
            let metadata = fs::symlink_metadata(entry.path())?;
            if metadata.file_type().is_symlink() {
                continue;
            }
            let target = dest.join(entry.file_name());
            if metadata.is_dir() {
                pending.push((entry.path(), target, depth + 1));
            } else if metadata.is_file() {
                fs::copy(entry.path(), &target)?;
                copied += 1;
            }
        }
    }
    Ok(copied)
}

pub(super) fn apply_path_map(conn: &Connection, map: &[(PathBuf, PathBuf)]) -> AppResult<usize> {
    if map.is_empty() {
        return Ok(0);
    }
    let existing: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [PATH_MAP_KEY],
            |row| row.get(0),
        )
        .optional()?;
    if existing.is_some() {
        return Ok(0);
    }
    let rows = {
        let mut stmt =
            conn.prepare("SELECT id, source FROM projects WHERE source_type = 'path'")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut changed = 0;
    for (id, source) in rows {
        let Some(mapped) = map_one(&source, map) else {
            continue;
        };
        conn.execute(
            "UPDATE projects SET source = ?2 WHERE id = ?1",
            params![id, mapped],
        )?;
        changed += 1;
    }
    set_setting(
        conn,
        PATH_MAP_KEY,
        &serde_json::to_string(&map.iter().map(pair_text).collect::<Vec<_>>())
            .map_err(|err| ApiError::Internal(err.to_string()))?,
    )?;
    Ok(changed)
}

fn map_one(source: &str, map: &[(PathBuf, PathBuf)]) -> Option<String> {
    let path = Path::new(source);
    for (old, new) in map {
        if let Ok(rest) = path.strip_prefix(old) {
            return Some(new.join(rest).display().to_string());
        }
    }
    None
}

fn missing_paths(conn: &Connection, cfg: &Config) -> AppResult<Vec<String>> {
    let mut missing = BTreeSet::new();
    let sources = {
        let mut stmt = conn.prepare("SELECT source FROM projects WHERE source_type = 'path'")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for source in sources {
        let path = Path::new(&source);
        if !path.is_dir() {
            missing.insert(source);
        }
    }
    for root in &cfg.project_roots {
        if !root.is_dir() {
            missing.insert(root.display().to_string());
        }
    }
    Ok(missing.into_iter().collect())
}

fn set_setting(conn: &Connection, key: &str, value: &str) -> AppResult<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn pair_text((old, new): &(PathBuf, PathBuf)) -> String {
    format!("{}={}", old.display(), new.display())
}

pub(super) fn parse_path_map(raw: &str) -> anyhow::Result<Vec<(PathBuf, PathBuf)>> {
    let mut map = Vec::new();
    for item in raw
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        let Some((old, new)) = item.split_once('=') else {
            return Err(anyhow::anyhow!(
                "KOREOGRAF_PATH_MAP must use OLD=NEW with absolute paths"
            ));
        };
        let old = PathBuf::from(old.trim());
        let new = PathBuf::from(new.trim());
        if !old.is_absolute() || !new.is_absolute() {
            return Err(anyhow::anyhow!(
                "KOREOGRAF_PATH_MAP must use OLD=NEW with absolute paths"
            ));
        }
        map.push((old, new));
    }
    Ok(map)
}

fn describe(err: &ApiError) -> String {
    let key = err.to_string();
    let prose = match key.as_str() {
        "the_backup_is_empty_or_too_large" => "The backup is empty or too large.",
        "the_backup_cannot_be_read" => "The backup cannot be read. It is truncated or not a zip.",
        "the_backup_has_an_unknown_format" => "The backup has an unknown manifest format.",
        "the_backup_does_not_contain_a_koreograf_database" => {
            "The backup does not contain a Koreograf database."
        }
        "the_backup_does_not_contain_a_key" => "The backup does not contain secret.key.",
        "the_key_in_the_backup_is_invalid" => "The key in the backup is invalid.",
        "the_database_in_the_backup_is_damaged" => "The database in the backup is damaged.",
        "the_data_directory_is_not_empty" => "The data directory is not empty.",
        _ => return key,
    };
    prose.to_string()
}

fn env_path(key: &str) -> Option<PathBuf> {
    let value = env_string(key);
    if value.is_empty() {
        None
    } else {
        Some(PathBuf::from(value))
    }
}

fn env_string(key: &str) -> String {
    std::env::var(key).unwrap_or_default().trim().to_string()
}

fn env_flag(key: &str) -> bool {
    matches!(
        env_string(key).to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "ja"
    )
}

const MIN_SERVER_VERSION: u32 = 130_000;

impl MigrationStatus {
    pub(crate) fn empty_tables() -> Vec<TableProgress> {
        portable::TABLES
            .iter()
            .map(|table| TableProgress {
                table,
                rows: 0,
                done: false,
            })
            .collect()
    }
}

pub(crate) fn parse_form_target(
    host: &str,
    port: u16,
    database: &str,
    user: &str,
    password: &str,
    sslmode: &str,
    ca_file: Option<&str>,
) -> Result<PostgresConfig, ApiError> {
    let host = host.trim();
    let database = database.trim();
    let user = user.trim();
    let sslmode = sslmode.trim();
    let sslmode = if sslmode.is_empty() {
        "require"
    } else {
        sslmode
    };
    if host.is_empty() || database.is_empty() || user.is_empty() || port == 0 {
        return Err(ApiError::bad("database_target_is_invalid"));
    }
    let mode =
        SslMode::parse(sslmode).ok_or_else(|| ApiError::bad("database_target_is_invalid"))?;
    let mut url = url::Url::parse("postgresql://localhost")
        .map_err(|_| ApiError::bad("database_target_is_invalid"))?;
    url.set_username(user)
        .map_err(|_| ApiError::bad("database_target_is_invalid"))?;
    url.set_password((!password.is_empty()).then_some(password))
        .map_err(|_| ApiError::bad("database_target_is_invalid"))?;
    url.set_host(Some(host))
        .map_err(|_| ApiError::bad("database_target_is_invalid"))?;
    url.set_port(Some(port))
        .map_err(|_| ApiError::bad("database_target_is_invalid"))?;
    url.set_path(&format!("/{database}"));
    url.query_pairs_mut().append_pair("sslmode", mode.as_str());
    let ca_file = ca_file
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    match config::parse_database_config(url.as_str(), None, ca_file) {
        Ok(DatabaseConfig::Postgres(target)) => Ok(target),
        _ => Err(ApiError::bad("database_target_is_invalid")),
    }
}

pub(crate) async fn run_checks(target: &PostgresConfig, source: &Path) -> Vec<CheckResult> {
    let mut checks = Vec::with_capacity(6);
    match check_source(source) {
        Ok(()) => checks.push(check(
            "source_schema",
            true,
            "database_check_source_schema_ok",
        )),
        Err(_) => checks.push(check(
            "source_schema",
            false,
            "database_check_source_schema_failed",
        )),
    }
    match crate::backend::connect_client(target).await {
        Err(err) => {
            tracing::warn!(error = %redact(&err.to_string(), target), "database target is unreachable");
            for id in DATABASE_CHECK_IDS {
                let key = if id == "reachable" {
                    "database_check_unreachable"
                } else {
                    "database_check_not_run"
                };
                checks.push(check(id, false, key));
            }
            checks.push(check("empty", false, "database_check_not_run"));
        }
        Ok(client) => {
            checks.push(check("reachable", true, "database_check_reachable_ok"));
            checks.push(tls_check(&client, target.sslmode).await);
            checks.push(server_version_check(&client).await);
            checks.push(rights_check(&client).await);
            checks.push(empty_check(&client).await);
        }
    }
    checks
}

fn check(id: &'static str, ok: bool, key: &'static str) -> CheckResult {
    CheckResult { id, ok, key }
}

pub(crate) fn all_passed(checks: &[CheckResult]) -> bool {
    checks.iter().all(|item| item.ok)
}

pub(crate) fn audit_entry(user: &str, target: &PostgresConfig) -> AuditEntry {
    AuditEntry {
        user: user.to_string(),
        at: db::now(),
        host: target.target(),
    }
}

pub(crate) fn audit_line(entry: &AuditEntry) -> String {
    format!(
        "database migration: user={} at={} target={}",
        entry.user, entry.at, entry.host
    )
}

fn redact(message: &str, target: &PostgresConfig) -> String {
    let password = target.password();
    if password.is_empty() {
        message.to_string()
    } else {
        message.replace(password, "***")
    }
}

async fn tls_check(client: &Client, mode: SslMode) -> CheckResult {
    if mode == SslMode::Disable {
        return check("tls", true, "database_check_tls_disabled");
    }
    let encrypted = client
        .query_one(
            "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()",
            &[],
        )
        .await
        .ok()
        .and_then(|row| row.get::<_, Option<bool>>(0));
    match encrypted {
        Some(true) => check("tls", true, "database_check_tls_ok"),
        Some(false) if mode == SslMode::Prefer => check("tls", true, "database_check_tls_disabled"),
        Some(false) => check("tls", false, "database_check_tls_failed"),
        None => check("tls", true, "database_check_tls_ok"),
    }
}

async fn server_version_check(client: &Client) -> CheckResult {
    let version = client
        .query_one("SHOW server_version_num", &[])
        .await
        .ok()
        .and_then(|row| row.get::<_, String>(0).parse::<u32>().ok())
        .unwrap_or(0);
    if version >= MIN_SERVER_VERSION {
        check("server_version", true, "database_check_server_version_ok")
    } else {
        check(
            "server_version",
            false,
            "database_check_server_version_failed",
        )
    }
}

async fn rights_check(client: &Client) -> CheckResult {
    let can_create = client
        .query_one(
            "SELECT has_schema_privilege(current_schema(), 'CREATE')",
            &[],
        )
        .await
        .ok()
        .and_then(|row| row.get::<_, Option<bool>>(0));
    if can_create == Some(true) {
        check("rights", true, "database_check_rights_ok")
    } else {
        check("rights", false, "database_check_rights_failed")
    }
}

async fn empty_check(client: &Client) -> CheckResult {
    let tables = match client
        .query(
            "SELECT table_name FROM information_schema.tables
             WHERE table_schema = current_schema() AND table_type = 'BASE TABLE'",
            &[],
        )
        .await
    {
        Ok(tables) => tables,
        Err(_) => return check("empty", false, "database_check_not_empty_failed"),
    };
    for row in tables {
        let table: String = row.get(0);
        if table == "schema_meta" {
            continue;
        }
        let sql = format!("SELECT EXISTS (SELECT 1 FROM {} LIMIT 1)", quote(&table));
        match client.query_one(&sql, &[]).await {
            Ok(row) => {
                let exists: bool = row.get(0);
                if exists {
                    return check("empty", false, "database_check_not_empty_failed");
                }
            }
            Err(_) => return check("empty", false, "database_check_not_empty_failed"),
        }
    }
    check("empty", true, "database_check_empty_ok")
}

pub fn db_migrate_requested<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut args = args.into_iter().skip(1);
    args.next().is_some_and(|arg| arg.as_ref() == "db")
        && args.next().is_some_and(|arg| arg.as_ref() == "migrate")
}

pub async fn db_migrate(args: &[String]) -> anyhow::Result<i32> {
    let Some(url) = target_argument(args)? else {
        eprintln!("Usage: koreograf db migrate --to postgres://user@host/database");
        return Ok(2);
    };
    match run(&url).await {
        Ok(()) => Ok(0),
        Err(err) => {
            eprintln!("Database migration failed: {err}");
            Ok(1)
        }
    }
}

pub(super) fn target_argument(args: &[String]) -> anyhow::Result<Option<String>> {
    let mut target = None;
    let mut args = args.iter().skip(3);
    while let Some(arg) = args.next() {
        if let Some(value) = arg.strip_prefix("--to=") {
            if target.is_some() || value.is_empty() {
                return Ok(None);
            }
            target = Some(value.to_string());
        } else if arg == "--to" {
            let Some(value) = args.next() else {
                return Ok(None);
            };
            if target.is_some() || value.is_empty() {
                return Ok(None);
            }
            target = Some(value.clone());
        } else {
            return Ok(None);
        }
    }
    Ok(target)
}

async fn run(url: &str) -> anyhow::Result<()> {
    let target = parse_target(url)?;
    let cfg = Config::from_env()?;
    let data_dir = std::path::absolute(&cfg.data_dir)?;
    let _lock = lock_data_directory(&data_dir)?;
    let source = data_dir.join("koreograf.db");
    if !source.is_file() {
        anyhow::bail!(
            "{} does not contain a SQLite database to copy.",
            data_dir.display()
        );
    }
    check_source(&source)?;
    let client = crate::backend::connect_client(&target).await?;
    precheck(&client).await?;
    let rows = match copy_source(&client, &source, |_, _| {}).await {
        Ok(rows) => rows,
        Err(err) => {
            return Err(anyhow::anyhow!(
                "{err}. The target was rolled back and can be reused."
            ));
        }
    };
    println!("Copied {rows} rows into {} tables.", portable::TABLES.len());
    println!("Set this value before the next start and restart Koreograf:");
    println!("KOREOGRAF_DATABASE_URL='{}'", target_url(&target));
    if !target.password().is_empty() {
        println!("The password is not printed. Keep it in KOREOGRAF_DATABASE_PASSWORD_FILE.");
    }
    Ok(())
}

pub(crate) async fn copy_source<F>(
    client: &Client,
    source: &Path,
    progress: F,
) -> anyhow::Result<i64>
where
    F: FnMut(&'static str, i64),
{
    db::ensure_postgres_schema(client).await?;
    client.batch_execute("BEGIN").await?;
    let copied = async {
        portable::copy_from_sqlite_with(client, source, false, progress).await?;
        let rows = portable::verify_counts(client, source).await?;
        portable::set_schema_version(client).await?;
        Ok::<i64, ApiError>(rows)
    }
    .await;
    match copied {
        Ok(rows) => {
            client.batch_execute("COMMIT").await?;
            Ok(rows)
        }
        Err(err) => {
            let _ = client.batch_execute("ROLLBACK").await;
            Err(anyhow::anyhow!("{err}"))
        }
    }
}

pub(super) fn parse_target(url: &str) -> anyhow::Result<PostgresConfig> {
    let password_file = migrate_env_path("KOREOGRAF_DATABASE_PASSWORD_FILE");
    let ca_file = migrate_env_path("KOREOGRAF_DATABASE_CA_FILE");
    match config::parse_database_config(url, password_file, ca_file) {
        Ok(DatabaseConfig::Postgres(target)) => Ok(target),
        Ok(DatabaseConfig::Sqlite) => {
            anyhow::bail!("db migrate needs a postgres:// or postgresql:// target.")
        }
        Err(err) => anyhow::bail!("{err}"),
    }
}

fn migrate_env_path(name: &str) -> Option<PathBuf> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn check_source(source: &Path) -> anyhow::Result<()> {
    let conn = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.pragma_update(None, "query_only", true)?;
    let version = db::schema_version(&conn)?;
    if version != db::SCHEMA_VERSION {
        anyhow::bail!(
            "The SQLite database uses schema {version}, but this build copies schema {}. Start the current build once against the SQLite database before copying it.",
            db::SCHEMA_VERSION
        );
    }
    Ok(())
}

pub(crate) async fn precheck(client: &Client) -> anyhow::Result<()> {
    let version: String = client
        .query_one("SHOW server_version_num", &[])
        .await?
        .get(0);
    let version: u32 = version.parse().unwrap_or(0);
    if version < MIN_SERVER_VERSION {
        anyhow::bail!("PostgreSQL {version} is not supported. Use PostgreSQL 13 or newer.");
    }
    let can_create: Option<bool> = client
        .query_one(
            "SELECT has_schema_privilege(current_schema(), 'CREATE')",
            &[],
        )
        .await?
        .get(0);
    if can_create != Some(true) {
        anyhow::bail!("The PostgreSQL user cannot create tables in the current schema.");
    }
    let tables = client
        .query(
            "SELECT table_name FROM information_schema.tables
             WHERE table_schema = current_schema() AND table_type = 'BASE TABLE'",
            &[],
        )
        .await?;
    for row in tables {
        let table: String = row.get(0);
        if table == "schema_meta" {
            continue;
        }
        let sql = format!("SELECT EXISTS (SELECT 1 FROM {} LIMIT 1)", quote(&table));
        let exists: bool = client.query_one(&sql, &[]).await?.get(0);
        if exists {
            anyhow::bail!("The PostgreSQL target is not empty: table {table} already holds rows.");
        }
    }
    Ok(())
}

pub(crate) fn target_url(target: &PostgresConfig) -> String {
    let mut url = match url::Url::parse("postgresql://localhost") {
        Ok(url) => url,
        Err(_) => {
            return format!(
                "postgresql://{}:{}/{}",
                target.host, target.port, target.database
            )
        }
    };
    let _ = url.set_username(&target.user);
    let _ = url.set_password(None);
    let _ = url.set_host(Some(&target.host));
    let _ = url.set_port(Some(target.port));
    url.set_path(&format!("/{}", target.database));
    url.query_pairs_mut()
        .append_pair("sslmode", target.sslmode.as_str());
    url.to_string()
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

const LABEL_PLAYBOOK: usize = 120;
const LABEL_ROLE: usize = 80;
const LABEL_TEAM: usize = 80;
const LABEL_TEMPLATE: usize = 80;
const LABEL_TOOL: usize = 32;
/// The two closes of one job land before this many other jobs finish.
/// Older ids are dropped so the set does not grow for the process lifetime.
pub(super) const CLOSED_LIMIT: usize = 1024;
pub(super) const HOST_LIMIT: usize = 1000;

/// Tool, entry path, team, and template stored on the job.
pub(crate) fn job_labels(job: &db::Job) -> JobLabels {
    let params = db::json_object(&job.parameters);
    let tool = params
        .get("tool")
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .unwrap_or(job.tool.as_str());
    let playbook = params
        .get("entrypoint")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let template = params
        .get("template_name")
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .unwrap_or(job.name.as_str());
    JobLabels {
        tool: tool.to_string(),
        playbook: playbook.to_string(),
        team_id: job.team_id.clone(),
        template: template.to_string(),
    }
}

struct OpenJob {
    tool: String,
    playbook: String,
    team_id: String,
    template: String,
    started: Instant,
    observer: PlayObserver,
}

struct HostLast {
    at: i64,
    success: bool,
}

struct Book {
    started: BTreeMap<(String, String), u64>,
    finished: BTreeMap<(String, String, String), u64>,
    durations: BTreeMap<(String, String, String), DurationHistogram>,
    roles: BTreeMap<(String, String, &'static str), u64>,
    host_last: BTreeMap<(String, String), HostLast>,
    host_order: VecDeque<(String, String)>,
    open: HashMap<String, OpenJob>,
    closed: HashSet<String>,
    closed_order: VecDeque<String>,
}

const DURATION_BUCKETS: [f64; 12] = [
    1.0, 5.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0, 3600.0, 7200.0, 21600.0,
];

#[derive(Default)]
struct DurationHistogram {
    buckets: [u64; DURATION_BUCKETS.len()],
    count: u64,
    sum: f64,
}

impl DurationHistogram {
    fn observe(&mut self, seconds: f64) {
        self.count += 1;
        self.sum += seconds;
        for (bucket, bound) in self.buckets.iter_mut().zip(DURATION_BUCKETS.iter()) {
            if seconds <= *bound {
                *bucket += 1;
            }
        }
    }
}

pub(crate) struct Metrics {
    inner: Mutex<Book>,
}

struct RoleSummary {
    role: String,
    ok: u64,
    changed: u64,
    failed: u64,
    unreachable: u64,
    skipped: u64,
}

enum Step {
    Host {
        role: Option<String>,
        result: &'static str,
    },
    Done(RoleSummary),
}

#[derive(Default)]
struct HostTally {
    ok: u64,
    changed: u64,
    failed: u64,
    unreachable: u64,
    skipped: u64,
}

impl HostTally {
    fn add(&mut self, result: &str) {
        match result {
            "ok" => self.ok += 1,
            "changed" => self.changed += 1,
            "failed" => self.failed += 1,
            "unreachable" => self.unreachable += 1,
            "skipped" => self.skipped += 1,
            _ => {}
        }
    }

    fn result(&self) -> &'static str {
        if self.unreachable > 0 {
            "unreachable"
        } else if self.failed > 0 {
            "failed"
        } else if self.changed > 0 {
            "changed"
        } else if self.ok > 0 {
            "ok"
        } else {
            "skipped"
        }
    }
}

enum LogEv {
    Host {
        playbook: String,
        role: String,
        result: &'static str,
    },
    Done {
        playbook: String,
        summary: RoleSummary,
    },
}

struct ClosedJob {
    tool: String,
    playbook: String,
    team_id: String,
    template: String,
    status: String,
    duration_ms: u64,
    summary: Option<RoleSummary>,
    hosts: Vec<db::HostRun>,
}

#[derive(Default)]
struct PlayObserver {
    role: Option<String>,
    ok: u64,
    changed: u64,
    failed: u64,
    unreachable: u64,
    skipped: u64,
    hosts: BTreeMap<(String, String), HostTally>,
    saw_play: bool,
    saw_host: bool,
    saw_work: bool,
}

impl Metrics {
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(Book {
                started: BTreeMap::new(),
                finished: BTreeMap::new(),
                durations: BTreeMap::new(),
                roles: BTreeMap::new(),
                host_last: BTreeMap::new(),
                host_order: VecDeque::new(),
                open: HashMap::new(),
                closed: HashSet::new(),
                closed_order: VecDeque::new(),
            }),
        }
    }

    pub(crate) fn begin(&self, meta: &JobMeta<'_>) {
        let Some(open) = self.record_begin(meta) else {
            return;
        };
        tracing::info!(
            target: "koreograf::job",
            job_id = meta.job_id,
            team_id = %open.team_id,
            tool = %open.tool,
            playbook = %open.playbook,
            template = %open.template,
            "job started"
        );
    }

    pub(crate) fn observe(&self, job_id: &str, line: &str) {
        let Some(events) = self.record_line(job_id, line) else {
            return;
        };
        emit(job_id, events);
    }

    /// Drops an observation for a job that no process owns any more.
    pub(crate) fn discard(&self, job_id: &str) {
        if let Ok(mut book) = self.inner.lock() {
            book.open.remove(job_id);
        }
    }

    #[cfg(test)]
    pub(crate) fn is_open(&self, job_id: &str) -> bool {
        self.inner
            .lock()
            .map(|book| book.open.contains_key(job_id))
            .unwrap_or(false)
    }

    /// A tag filter reached hosts and never ran a task other than Gathering Facts.
    pub(crate) fn tag_filter_matched_nothing(&self, job_id: &str) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|book| {
                let open = book.open.get(job_id)?;
                (open.tool == "ansible").then_some(open.observer.matched_nothing())
            })
            .unwrap_or(false)
    }

    pub(crate) fn close(
        &self,
        job_id: &str,
        status: &str,
        fallback: Option<&JobMeta<'_>>,
    ) -> Vec<db::HostRun> {
        let Some(closed) = self.record_close(job_id, status, false, fallback) else {
            return Vec::new();
        };
        if let Some(summary) = &closed.summary {
            log_role_finished(job_id, &closed.playbook, summary);
        }
        tracing::info!(
            target: "koreograf::job",
            job_id,
            team_id = %closed.team_id,
            tool = %closed.tool,
            playbook = %closed.playbook,
            template = %closed.template,
            status = %closed.status,
            duration_ms = closed.duration_ms,
            "job finished"
        );
        closed.hosts
    }

    /// Counts a terminal job that never reached `begin`. A later `close` is a no-op.
    pub(crate) fn finish_unstarted(&self, meta: &JobMeta<'_>, status: &str) {
        let Some(closed) = self.record_close(meta.job_id, status, true, Some(meta)) else {
            return;
        };
        tracing::info!(
            target: "koreograf::job",
            job_id = meta.job_id,
            team_id = %closed.team_id,
            tool = %closed.tool,
            playbook = %closed.playbook,
            template = %closed.template,
            status = %closed.status,
            duration_ms = closed.duration_ms,
            "job finished"
        );
    }

    pub(crate) fn render(&self, caches: &[CacheGauge], pending: u64) -> String {
        let Ok(book) = self.inner.lock() else {
            return String::new();
        };
        let mut out = String::new();
        render_job_counters(&mut out, &book);
        render_durations(&mut out, &book);
        render_job_gauges(&mut out, &book, pending);
        render_roles(&mut out, &book);
        render_hosts(&mut out, &book);
        render_cache(&mut out, caches);
        out
    }

    fn record_begin(&self, meta: &JobMeta<'_>) -> Option<OpenJob> {
        let mut book = self.inner.lock().ok()?;
        if book.open.contains_key(meta.job_id) || book.closed.contains(meta.job_id) {
            return None;
        }
        let open = OpenJob {
            tool: sanitize_label(meta.tool, LABEL_TOOL),
            playbook: sanitize_label(meta.playbook, LABEL_PLAYBOOK),
            team_id: sanitize_label(meta.team_id, LABEL_TEAM),
            template: sanitize_label(meta.template, LABEL_TEMPLATE),
            started: Instant::now(),
            observer: PlayObserver::default(),
        };
        *book
            .started
            .entry((open.tool.clone(), open.playbook.clone()))
            .or_default() += 1;
        book.open.insert(meta.job_id.to_string(), clone_open(&open));
        Some(open)
    }

    fn record_line(&self, job_id: &str, line: &str) -> Option<Vec<LogEv>> {
        let mut book = self.inner.lock().ok()?;
        let open = book.open.get_mut(job_id)?;
        if open.tool != "ansible" {
            return None;
        }
        let playbook = open.playbook.clone();
        let steps = open.observer.push(line);
        let mut events = Vec::new();
        for step in steps {
            match step {
                Step::Host { role, result, .. } => {
                    if let Some(role) = role {
                        *book
                            .roles
                            .entry((playbook.clone(), role.clone(), result))
                            .or_default() += 1;
                        events.push(LogEv::Host {
                            playbook: playbook.clone(),
                            role,
                            result,
                        });
                    }
                }
                Step::Done(summary) => events.push(LogEv::Done {
                    playbook: playbook.clone(),
                    summary,
                }),
            }
        }
        Some(events)
    }

    fn record_close(
        &self,
        job_id: &str,
        status: &str,
        only_unstarted: bool,
        fallback: Option<&JobMeta<'_>>,
    ) -> Option<ClosedJob> {
        let mut book = self.inner.lock().ok()?;
        if book.closed.contains(job_id) {
            return None;
        }
        let status = terminal_status(status).to_string();
        let (closed, ran) = close_job(&mut book, job_id, status, only_unstarted, fallback)?;
        record_outcome(&mut book, &closed, ran);
        remember_closed(&mut book, job_id);
        Some(closed)
    }
}

fn render_job_counters(out: &mut String, book: &Book) {
    family(
        out,
        "koreograf_jobs_started_total",
        "counter",
        "Jobs that began execution.",
    );
    for ((tool, playbook), value) in &book.started {
        sample(
            out,
            "koreograf_jobs_started_total",
            &[("tool", tool), ("playbook", playbook)],
            *value,
        );
    }
    family(
        out,
        "koreograf_jobs_finished_total",
        "counter",
        "Jobs that reached a terminal status.",
    );
    for ((tool, playbook, status), value) in &book.finished {
        sample(
            out,
            "koreograf_jobs_finished_total",
            &[("tool", tool), ("playbook", playbook), ("status", status)],
            *value,
        );
    }
}

fn render_durations(out: &mut String, book: &Book) {
    family(
        out,
        "koreograf_job_duration_seconds",
        "histogram",
        "Runtime of jobs that began execution, in seconds.",
    );
    for ((tool, playbook, status), histogram) in &book.durations {
        for (bucket, bound) in histogram.buckets.iter().zip(DURATION_BUCKETS.iter()) {
            let le = bound.to_string();
            sample(
                out,
                "koreograf_job_duration_seconds_bucket",
                &[
                    ("tool", tool),
                    ("playbook", playbook),
                    ("status", status),
                    ("le", &le),
                ],
                *bucket,
            );
        }
        sample(
            out,
            "koreograf_job_duration_seconds_bucket",
            &[
                ("tool", tool),
                ("playbook", playbook),
                ("status", status),
                ("le", "+Inf"),
            ],
            histogram.count,
        );
        sample_float(
            out,
            "koreograf_job_duration_seconds_sum",
            &[("tool", tool), ("playbook", playbook), ("status", status)],
            histogram.sum,
        );
        sample(
            out,
            "koreograf_job_duration_seconds_count",
            &[("tool", tool), ("playbook", playbook), ("status", status)],
            histogram.count,
        );
    }
}

fn render_job_gauges(out: &mut String, book: &Book, pending: u64) {
    family(
        out,
        "koreograf_jobs_pending",
        "gauge",
        "Jobs waiting for a runner.",
    );
    sample(out, "koreograf_jobs_pending", &[], pending);
    family(
        out,
        "koreograf_jobs_running",
        "gauge",
        "Jobs currently executing.",
    );
    sample(out, "koreograf_jobs_running", &[], as_u64(book.open.len()));
}

fn render_roles(out: &mut String, book: &Book) {
    family(
        out,
        "koreograf_role_results_total",
        "counter",
        "Ansible role task results seen in playbook output.",
    );
    for ((playbook, role, result), value) in &book.roles {
        sample(
            out,
            "koreograf_role_results_total",
            &[("playbook", playbook), ("role", role), ("result", result)],
            *value,
        );
    }
}

fn render_hosts(out: &mut String, book: &Book) {
    family(
        out,
        "koreograf_host_last_run_timestamp_seconds",
        "gauge",
        "Last Ansible run per host and playbook, in Unix seconds.",
    );
    for ((host, playbook), last) in &book.host_last {
        sample(
            out,
            "koreograf_host_last_run_timestamp_seconds",
            &[("host", host), ("playbook", playbook)],
            u64::try_from(last.at).unwrap_or(0),
        );
    }
    family(
        out,
        "koreograf_host_last_run_success",
        "gauge",
        "1 when the last Ansible run per host and playbook had no failed or unreachable result.",
    );
    for ((host, playbook), last) in &book.host_last {
        sample(
            out,
            "koreograf_host_last_run_success",
            &[("host", host), ("playbook", playbook)],
            u64::from(last.success),
        );
    }
}

fn render_cache(out: &mut String, caches: &[CacheGauge]) {
    render_cache_counts(out, caches);
    render_cache_bytes(out, caches);
}

fn render_cache_counts(out: &mut String, caches: &[CacheGauge]) {
    family(
        out,
        "koreograf_cache_collections",
        "gauge",
        "Ansible collections stored in the team cache.",
    );
    for gauge in caches {
        sample(
            out,
            "koreograf_cache_collections",
            &[("team_id", &gauge.team_id), ("team", &gauge.team)],
            gauge.collections,
        );
    }
    family(
        out,
        "koreograf_cache_roles",
        "gauge",
        "Ansible roles stored in the team cache.",
    );
    for gauge in caches {
        sample(
            out,
            "koreograf_cache_roles",
            &[("team_id", &gauge.team_id), ("team", &gauge.team)],
            gauge.roles,
        );
    }
}

fn render_cache_bytes(out: &mut String, caches: &[CacheGauge]) {
    family(
        out,
        "koreograf_cache_bytes",
        "gauge",
        "Cache size in bytes.",
    );
    for gauge in caches {
        let labels = [
            ("team_id", gauge.team_id.as_str()),
            ("team", gauge.team.as_str()),
        ];
        sample(
            out,
            "koreograf_cache_bytes",
            &[labels[0], labels[1], ("kind", "collections")],
            gauge.collections_bytes,
        );
        sample(
            out,
            "koreograf_cache_bytes",
            &[labels[0], labels[1], ("kind", "roles")],
            gauge.roles_bytes,
        );
        sample(
            out,
            "koreograf_cache_bytes",
            &[labels[0], labels[1], ("kind", "tofu")],
            gauge.tofu_bytes,
        );
    }
}

fn close_job(
    book: &mut Book,
    job_id: &str,
    status: String,
    only_unstarted: bool,
    fallback: Option<&JobMeta<'_>>,
) -> Option<(ClosedJob, bool)> {
    if let Some(mut open) = book.open.remove(job_id) {
        if only_unstarted {
            book.open.insert(job_id.to_string(), open);
            return None;
        }
        let summary = open.observer.finish();
        let hosts = open.observer.host_runs(&open.playbook);
        let duration_ms = u64::try_from(open.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        return Some((
            ClosedJob {
                tool: open.tool,
                playbook: open.playbook,
                team_id: open.team_id,
                template: open.template,
                status,
                duration_ms,
                summary,
                hosts,
            },
            true,
        ));
    }
    let (tool, playbook, team_id, template) = match fallback {
        Some(meta) => (
            sanitize_label(meta.tool, LABEL_TOOL),
            sanitize_label(meta.playbook, LABEL_PLAYBOOK),
            sanitize_label(meta.team_id, LABEL_TEAM),
            sanitize_label(meta.template, LABEL_TEMPLATE),
        ),
        None => (
            "-".to_string(),
            "-".to_string(),
            "-".to_string(),
            "-".to_string(),
        ),
    };
    Some((
        ClosedJob {
            tool,
            playbook,
            team_id,
            template,
            status,
            duration_ms: 0,
            summary: None,
            hosts: Vec::new(),
        },
        false,
    ))
}

fn record_outcome(book: &mut Book, closed: &ClosedJob, ran: bool) {
    *book
        .finished
        .entry((
            closed.tool.clone(),
            closed.playbook.clone(),
            closed.status.clone(),
        ))
        .or_default() += 1;
    if !ran {
        return;
    }
    book.durations
        .entry((
            closed.tool.clone(),
            closed.playbook.clone(),
            closed.status.clone(),
        ))
        .or_default()
        .observe(closed.duration_ms as f64 / 1000.0);
    let at = jiff::Timestamp::now().as_second();
    let mut latest: BTreeMap<(String, String), bool> = BTreeMap::new();
    for run in &closed.hosts {
        let key = (run.host.clone(), run.playbook.clone());
        latest
            .entry(key)
            .and_modify(|success| *success &= run.success())
            .or_insert_with(|| run.success());
    }
    for (key, success) in latest {
        remember_host(book, key, HostLast { at, success });
    }
}

fn remember_host(book: &mut Book, key: (String, String), last: HostLast) {
    if book.host_last.contains_key(&key) {
        book.host_order.retain(|item| item != &key);
    }
    book.host_order.push_back(key.clone());
    while book.host_order.len() > HOST_LIMIT {
        if let Some(old) = book.host_order.pop_front() {
            book.host_last.remove(&old);
        }
    }
    book.host_last.insert(key, last);
}

fn remember_closed(book: &mut Book, job_id: &str) {
    if book.closed.contains(job_id) {
        return;
    }
    let id = job_id.to_string();
    book.closed.insert(id.clone());
    book.closed_order.push_back(id);
    if book.closed_order.len() > CLOSED_LIMIT {
        if let Some(old) = book.closed_order.pop_front() {
            book.closed.remove(&old);
        }
    }
}

fn clone_open(open: &OpenJob) -> OpenJob {
    OpenJob {
        tool: open.tool.clone(),
        playbook: open.playbook.clone(),
        team_id: open.team_id.clone(),
        template: open.template.clone(),
        started: open.started,
        observer: PlayObserver::default(),
    }
}

fn emit(job_id: &str, events: Vec<LogEv>) {
    for event in events {
        match event {
            LogEv::Host {
                playbook,
                role,
                result,
            } if result == "failed" || result == "unreachable" => {
                tracing::warn!(
                    target: "koreograf::role",
                    job_id,
                    playbook,
                    role,
                    result,
                    "Rollenergebnis"
                );
            }
            LogEv::Host { .. } => {}
            LogEv::Done { playbook, summary } => log_role_finished(job_id, &playbook, &summary),
        }
    }
}

fn log_role_finished(job_id: &str, playbook: &str, summary: &RoleSummary) {
    tracing::info!(
        target: "koreograf::role",
        job_id,
        playbook,
        role = %summary.role,
        ok = summary.ok,
        changed = summary.changed,
        failed = summary.failed,
        unreachable = summary.unreachable,
        skipped = summary.skipped,
        "Rolle beendet"
    );
}

pub(crate) fn log_cache(data_dir: &Path, job_id: &str, team_id: &str) {
    let report = cacheinfo::team_cache(data_dir, team_id);
    log_cache_report(job_id, team_id, &report);
}

fn log_cache_report(job_id: &str, team_id: &str, report: &CacheReport) {
    tracing::info!(
        target: "koreograf::cache",
        job_id,
        team_id,
        collections = report.collections.len(),
        roles = report.roles.len(),
        collections_bytes = report.collections_bytes,
        roles_bytes = report.roles_bytes,
        tofu_bytes = report.tofu_bytes,
        "Cache-Stand"
    );
}

pub(crate) fn scrape(state: &Shared) -> String {
    let ids = cache_team_ids(&state.cfg.data_dir);
    let names = team_names(state, &ids);
    let gauges = gauges_from_dir(&state.cfg.data_dir, &names);
    let pending = state
        .store()
        .pending_jobs()
        .ok()
        .and_then(|count| u64::try_from(count).ok())
        .unwrap_or(0);
    state.metrics.render(&gauges, pending)
}

pub(crate) fn gauges_from_dir(data_dir: &Path, names: &HashMap<String, String>) -> Vec<CacheGauge> {
    cache_team_ids(data_dir)
        .into_iter()
        .map(|id| {
            let report = cacheinfo::team_cache(data_dir, &id);
            let team = names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| sanitize_label(&id, LABEL_TEAM));
            CacheGauge {
                team_id: sanitize_label(&id, LABEL_TEAM),
                team: sanitize_label(&team, LABEL_TEAM),
                collections: as_u64(report.collections.len()),
                roles: as_u64(report.roles.len()),
                collections_bytes: report.collections_bytes,
                roles_bytes: report.roles_bytes,
                tofu_bytes: report.tofu_bytes,
            }
        })
        .collect()
}

fn team_names(state: &Shared, ids: &[String]) -> HashMap<String, String> {
    let db = state.store();
    let mut names = HashMap::new();
    for id in ids {
        if let Ok(Some(team)) = db.team_by_id(id) {
            names.insert(id.clone(), team.name);
        }
    }
    names
}

fn cache_team_ids(data_dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(data_dir.join("cache")) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for entry in entries.flatten() {
        if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.is_empty() && !name.contains(['/', '\\']) {
                ids.push(name);
            }
        }
    }
    ids.sort();
    ids
}

fn as_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

fn terminal_status(status: &str) -> &str {
    match status {
        "successful" | "failed" | "canceled" => status,
        _ => "failed",
    }
}

impl PlayObserver {
    fn push(&mut self, line: &str) -> Vec<Step> {
        let cleaned = strip_ansi(line);
        let line = cleaned.trim();
        if line.is_empty() || line.starts_with("KOREOGRAF") {
            return Vec::new();
        }
        if line.starts_with("PLAY ") {
            self.saw_play = true;
            return self.end_role().into_iter().map(Step::Done).collect();
        }
        if host_result(line).is_some() || play_recap_host(line) {
            self.saw_host = true;
        }
        if let Some(task) = task_name(line) {
            if task != "Gathering Facts" {
                self.saw_work = true;
            }
            let mut steps = Vec::new();
            let next = role_of_task(&task);
            if self.role.as_deref() != next.as_deref() {
                if let Some(done) = self.end_role() {
                    steps.push(Step::Done(done));
                }
                self.role = next;
            }
            return steps;
        }
        let Some((result, host)) = host_result(line) else {
            return Vec::new();
        };
        let role = self.role.clone();
        let label = role.clone().unwrap_or_else(|| "-".to_string());
        self.hosts
            .entry((host.to_string(), label))
            .or_default()
            .add(result);
        if role.is_some() {
            match result {
                "ok" => self.ok += 1,
                "changed" => self.changed += 1,
                "failed" => self.failed += 1,
                "unreachable" => self.unreachable += 1,
                "skipped" => self.skipped += 1,
                _ => {}
            }
        }
        vec![Step::Host { role, result }]
    }

    fn finish(&mut self) -> Option<RoleSummary> {
        self.end_role()
    }

    fn host_runs(&self, playbook: &str) -> Vec<db::HostRun> {
        self.hosts
            .iter()
            .map(|((host, role), tally)| db::HostRun {
                host: host.clone(),
                playbook: playbook.to_string(),
                role: role.clone(),
                result: tally.result().to_string(),
                ok: tally.ok,
                changed: tally.changed,
                failed: tally.failed,
                unreachable: tally.unreachable,
                skipped: tally.skipped,
            })
            .collect()
    }

    fn matched_nothing(&self) -> bool {
        self.saw_play && self.saw_host && !self.saw_work
    }

    fn end_role(&mut self) -> Option<RoleSummary> {
        let role = self.role.take()?;
        let summary = RoleSummary {
            role,
            ok: self.ok,
            changed: self.changed,
            failed: self.failed,
            unreachable: self.unreachable,
            skipped: self.skipped,
        };
        self.ok = 0;
        self.changed = 0;
        self.failed = 0;
        self.unreachable = 0;
        self.skipped = 0;
        if summary.ok + summary.changed + summary.failed + summary.unreachable + summary.skipped
            == 0
        {
            None
        } else {
            Some(summary)
        }
    }
}

fn play_recap_host(line: &str) -> bool {
    let Some(marker) = line.find(" : ok=").or_else(|| line.find(": ok=")) else {
        return false;
    };
    let host = line[..marker].trim();
    !host.is_empty() && !host.contains(' ') && line.contains("changed=")
}

fn task_name(line: &str) -> Option<String> {
    let rest = line
        .strip_prefix("TASK ")
        .or_else(|| line.strip_prefix("RUNNING HANDLER "))?;
    let rest = rest.trim_start().strip_prefix('[')?;
    let end = rest.rfind(']')?;
    Some(rest[..end].trim().to_string())
}

fn role_of_task(task: &str) -> Option<String> {
    let (role, _) = task.split_once(" : ")?;
    let role = sanitize_label(role.trim(), LABEL_ROLE);
    if role == "-" {
        None
    } else {
        Some(role)
    }
}

fn host_result(line: &str) -> Option<(&'static str, &str)> {
    let (kind, rest) = line.split_once(':')?;
    let inner = rest.trim_start().strip_prefix('[')?;
    let end = inner.find(']')?;
    let host = inner[..end].split(" -> ").next()?.trim();
    if host.is_empty() {
        return None;
    }
    let result = match kind.trim() {
        "ok" => "ok",
        "changed" => "changed",
        "fatal" | "failed" => "failed",
        "unreachable" => "unreachable",
        "skipping" => "skipped",
        _ => return None,
    };
    Some((result, host))
}

fn strip_ansi(line: &str) -> Cow<'_, str> {
    if !line.contains('\u{1b}') {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.next() == Some('[') {
                for next in chars.by_ref() {
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(ch);
    }
    Cow::Owned(out)
}

fn sanitize_label(value: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for ch in value.chars().take(max_chars) {
        match ch {
            '\n' | '\r' | '\t' => out.push(' '),
            ch if ch.is_control() => {}
            ch => out.push(ch),
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        "-".to_string()
    } else {
        trimmed.to_string()
    }
}

fn prom_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '"' => out.push_str("\\\""),
            ch => out.push(ch),
        }
    }
    out
}

fn family(out: &mut String, name: &str, kind: &str, help: &str) {
    out.push_str("# HELP ");
    out.push_str(name);
    out.push(' ');
    out.push_str(help);
    out.push('\n');
    out.push_str("# TYPE ");
    out.push_str(name);
    out.push(' ');
    out.push_str(kind);
    out.push('\n');
}

fn sample(out: &mut String, name: &str, labels: &[(&str, &str)], value: u64) {
    sample_value(out, name, labels, &value.to_string());
}

fn sample_float(out: &mut String, name: &str, labels: &[(&str, &str)], value: f64) {
    sample_value(out, name, labels, &format!("{value:.3}"));
}

fn sample_value(out: &mut String, name: &str, labels: &[(&str, &str)], value: &str) {
    out.push_str(name);
    if !labels.is_empty() {
        out.push('{');
        for (index, (key, text)) in labels.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str(key);
            out.push_str("=\"");
            out.push_str(&prom_escape(text));
            out.push('"');
        }
        out.push('}');
    }
    out.push(' ');
    out.push_str(value);
    out.push('\n');
}

#[cfg(test)]
#[path = "prop.rs"]
mod prop;
