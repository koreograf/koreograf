use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::backend::Backend;
use crate::db::{self, Environment, Inventory, InventorySource};
use crate::error::{ApiError, ApiJson, AppResult};
use crate::features::activity;
use crate::features::identity::{AuthUser, Role};
use crate::features::inventories::{self as inventory, EffectiveVar, InventoryData, InventoryHost};
use crate::features::projects::{project_dir, read_project_file, visible_project};
use crate::http::{
    blank, check_static_ini, gate, no_content, require_description, require_name, team_header,
};
use crate::runner;
use crate::Shared;

use super::model::{NetboxResult, NetboxSource, DEFAULT_MAX_HOSTS, MASKED_VALUE, MAX_HOSTS_LIMIT};
use super::service::{
    check_request_endpoint, classify_inventory, fetch, parse_filters, parse_hosts, preview,
    source_json_with_collisions, test_connection, valid_token,
};

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/inventories/import", post(import_inventory))
        .route("/inventories/netbox", post(create_netbox))
        .route("/inventories/netbox/test", post(test_netbox))
        .route("/inventories/netbox/preview", post(preview_netbox))
        .route(
            "/inventories/constructed/preview",
            post(preview_constructed),
        )
        .route("/inventories/{id}/sync", post(sync_inventory))
        .route("/inventories/{id}/sources", post(add_source))
        .route(
            "/inventories/{id}/sources/{source_id}",
            get(get_source).put(update_source).delete(delete_source),
        )
        .route(
            "/inventories/{id}/sources/{source_id}/sync",
            post(sync_source),
        )
        .route("/inventories", get(list_inventories).post(create_inventory))
        .route("/inventories/{id}/hosts", get(list_inventory_hosts))
        .route("/inventories/{id}/hosts/{name}", get(get_inventory_host))
        .route(
            "/inventories/{id}/hosts/{name}/history",
            get(get_inventory_host_history),
        )
        .route("/inventories/{id}/groups", get(list_inventory_groups))
        .route("/inventories/{id}/groups/{name}", get(get_inventory_group))
        .route(
            "/inventories/{id}",
            get(get_inventory)
                .put(update_inventory)
                .delete(delete_inventory),
        )
        .route(
            "/environments",
            get(list_environments).post(create_environment),
        )
        .route(
            "/environments/{id}",
            get(get_environment)
                .put(update_environment)
                .delete(delete_environment),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourceInput {
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    project_id: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    api_endpoint: String,
    #[serde(default)]
    credential_id: String,
    #[serde(default)]
    token: String,
    #[serde(default = "yes")]
    validate_certs: bool,
    #[serde(default, rename = "ca_file")]
    _ca_file: String,
    #[serde(default)]
    group_by: Vec<String>,
    #[serde(default)]
    group_names_raw: bool,
    #[serde(default)]
    load_config_context: bool,
    #[serde(default = "default_max_hosts")]
    max_hosts: usize,
    #[serde(default)]
    query_filters: Vec<String>,
    #[serde(default = "yes")]
    virtual_machines: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ImportBody {
    project_id: String,
    path: String,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NetboxBody {
    name: String,
    #[serde(default)]
    api_endpoint: String,
    #[serde(default)]
    credential_id: String,
    #[serde(default)]
    token: String,
    #[serde(default = "yes")]
    validate_certs: bool,
    #[serde(default, rename = "ca_file")]
    _ca_file: String,
    #[serde(default)]
    group_by: Vec<String>,
    #[serde(default)]
    group_names_raw: bool,
    #[serde(default)]
    load_config_context: bool,
    #[serde(default = "default_max_hosts")]
    max_hosts: usize,
    #[serde(default)]
    query_filters: Vec<String>,
    #[serde(default = "yes")]
    virtual_machines: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NetboxTestBody {
    #[serde(default)]
    api_endpoint: String,
    #[serde(default)]
    credential_id: String,
    #[serde(default)]
    token: String,
    #[serde(default = "yes")]
    validate_certs: bool,
    #[serde(default, rename = "ca_file")]
    _ca_file: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NetboxPreviewBody {
    #[serde(default)]
    api_endpoint: String,
    #[serde(default)]
    credential_id: String,
    #[serde(default)]
    token: String,
    #[serde(default = "yes")]
    validate_certs: bool,
    #[serde(default, rename = "ca_file")]
    _ca_file: String,
    #[serde(default)]
    group_by: Vec<String>,
    #[serde(default)]
    group_names_raw: bool,
    #[serde(default)]
    load_config_context: bool,
    #[serde(default = "default_max_hosts")]
    max_hosts: usize,
    #[serde(default)]
    query_filters: Vec<String>,
    #[serde(default = "yes")]
    virtual_machines: bool,
}

fn yes() -> bool {
    true
}

fn default_max_hosts() -> usize {
    DEFAULT_MAX_HOSTS
}

#[derive(Deserialize)]
struct StoredNetbox {
    #[serde(default = "yes")]
    validate_certs: bool,
    #[serde(default)]
    group_by: Vec<String>,
    #[serde(default)]
    group_names_raw: bool,
    #[serde(default)]
    load_config_context: bool,
    #[serde(default = "default_max_hosts")]
    max_hosts: usize,
    #[serde(default)]
    query: Vec<(String, String)>,
    #[serde(default = "yes")]
    virtual_machines: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ConstructedPreviewBody {
    #[serde(default)]
    id: String,
    #[serde(default)]
    input_ids: Vec<String>,
    #[serde(default)]
    body: String,
}

#[derive(Serialize)]
pub(super) struct ConstructedPreviewResponse {
    host_count: usize,
    group_count: usize,
    hosts: Vec<String>,
    groups: Vec<ConstructedPreviewGroupResponse>,
    warnings: Vec<ConstructedPreviewWarningResponse>,
    sample_host: Option<ConstructedPreviewHostResponse>,
    variables: Vec<String>,
    hosts_truncated: bool,
    groups_truncated: bool,
}

#[derive(Serialize)]
struct ConstructedPreviewGroupResponse {
    name: String,
    host_count: usize,
}

#[derive(Serialize)]
struct ConstructedPreviewWarningResponse {
    key: String,
    name: String,
    field: String,
}

#[derive(Serialize)]
struct ConstructedPreviewHostResponse {
    name: String,
    vars: Vec<ConstructedPreviewVarResponse>,
}

#[derive(Serialize)]
struct ConstructedPreviewVarResponse {
    name: String,
    value: String,
    origin: String,
    masked: bool,
}

#[derive(Serialize)]
pub(super) struct NetboxTestResponse {
    version: String,
}

#[derive(Serialize)]
pub(super) struct NetboxPreviewResponse {
    host_count: usize,
    groups: Vec<NetboxPreviewGroupResponse>,
    sample_host: Option<NetboxPreviewHostResponse>,
    collisions: Vec<String>,
    dropped_vars: Vec<String>,
}

#[derive(Serialize)]
struct NetboxPreviewGroupResponse {
    name: String,
    host_count: usize,
}

#[derive(Serialize)]
struct NetboxPreviewHostResponse {
    name: String,
    vars: BTreeMap<String, String>,
}

#[derive(Serialize)]
pub(super) struct SourceDetailResponse {
    id: String,
    inventory_id: String,
    name: String,
    kind: String,
    source: Value,
    credential_id: Option<String>,
    host_count: usize,
    body: String,
}

pub async fn import_inventory(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<ImportBody>,
) -> AppResult<(StatusCode, Json<InventoryDetailResponse>)> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let path = body.path.trim();
    runner::check_relative(path).map_err(ApiError::from)?;
    if path.is_empty() {
        return Err(ApiError::bad("path_is_missing"));
    }
    let project = visible_project(&state, &body.project_id, &team)?;
    let root = project_dir(&state, &project)?;
    let text = read_project_file(&root, path)?;
    let found = classify_inventory(path, &text)
        .ok_or_else(|| ApiError::bad("the_file_is_not_an_inventory"))?;
    if found.format == "plugin" {
        return Err(ApiError::bad("plugin_files_are_not_copied_as_text_add_2"));
    }
    let vars_json = inventory::encode_inventory_vars(&inventory::read_inventory_vars(&root, path));
    let name = match blank(body.name) {
        Some(name) => require_name(&name)?,
        None => require_name(&file_stem(path))?,
    };
    let item = Inventory {
        id: Uuid::new_v4().to_string(),
        team_id: team,
        name,
        body: text,
        created_at: db::now(),
        source_kind: "project".into(),
        source_json: project_source_json(&project.id, path),
        credential_id: None,
        last_sync_at: String::new(),
        last_sync_status: String::new(),
        last_sync_by: String::new(),
        vars_json,
        admin_saved: user.is_admin,
    };
    let source_row = db::InventorySource {
        id: Uuid::new_v4().to_string(),
        inventory_id: item.id.clone(),
        name: file_stem(path),
        kind: "project".into(),
        source_json: item.source_json.clone(),
        credential_id: None,
        body: item.body.clone(),
        position: 0,
        created_at: item.created_at.clone(),
        vars_json: item.vars_json.clone(),
    };
    let db = state.store();
    db.insert_inventory(&item, std::slice::from_ref(&source_row), false)?;
    Ok((
        StatusCode::CREATED,
        Json(inventory_detail(&state, &item).await?),
    ))
}

pub async fn create_netbox(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<NetboxBody>,
) -> AppResult<(StatusCode, Json<InventoryDetailResponse>)> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let name = require_name(&body.name)?;
    let access = netbox_access(
        &state,
        &team,
        &body.credential_id,
        &body.token,
        &body.api_endpoint,
    )
    .await?;
    ensure_certificate_override(&state, &user, &team, true, body.validate_certs, None)?;
    let source = netbox_source_fields(NetboxFields {
        api_endpoint: &access.api_endpoint,
        validate_certs: body.validate_certs,
        group_by: &body.group_by,
        group_names_raw: body.group_names_raw,
        load_config_context: body.load_config_context,
        max_hosts: body.max_hosts,
        query_filters: &body.query_filters,
        virtual_machines: body.virtual_machines,
    })
    .await?;
    let fetched = fetch_netbox(&state, &source, &access.token).await?;
    let inventory_id = Uuid::new_v4().to_string();
    let item = Inventory {
        id: inventory_id,
        team_id: team.clone(),
        name: name.clone(),
        body: fetched.body,
        created_at: db::now(),
        source_kind: "netbox".into(),
        source_json: source_json_with_collisions(&source, &fetched.collisions).to_string(),
        credential_id: Some(access.credential_id.clone()),
        last_sync_at: String::new(),
        last_sync_status: String::new(),
        last_sync_by: String::new(),
        vars_json: "[]".into(),
        admin_saved: user.is_admin,
    };
    let source_row = db::InventorySource {
        id: Uuid::new_v4().to_string(),
        inventory_id: item.id.clone(),
        name: "netbox".into(),
        kind: "netbox".into(),
        source_json: item.source_json.clone(),
        credential_id: Some(access.credential_id),
        body: item.body.clone(),
        position: 0,
        created_at: item.created_at.clone(),
        vars_json: "[]".into(),
    };
    let db = state.store();
    db.insert_inventory(&item, std::slice::from_ref(&source_row), true)?;
    let item = db.inventory(&item.id)?.ok_or(ApiError::NotFound)?;
    let response = inventory_detail(&state, &item).await?;
    Ok((StatusCode::CREATED, Json(response)))
}

pub async fn test_netbox(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<NetboxTestBody>,
) -> AppResult<Json<NetboxTestResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let access = netbox_access(
        &state,
        &team,
        &body.credential_id,
        &body.token,
        &body.api_endpoint,
    )
    .await?;
    ensure_certificate_override(&state, &user, &team, true, body.validate_certs, None)?;
    let source =
        connection_source(&access.api_endpoint, &access.token, body.validate_certs).await?;
    let proxy = crate::features::operations::load(&state)?.proxy;
    let version = test_connection(&source, &access.token, &proxy)
        .await
        .map_err(ApiError::bad)?;
    Ok(Json(NetboxTestResponse { version }))
}

pub async fn preview_netbox(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<NetboxPreviewBody>,
) -> AppResult<Json<NetboxPreviewResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let access = netbox_access(
        &state,
        &team,
        &body.credential_id,
        &body.token,
        &body.api_endpoint,
    )
    .await?;
    ensure_certificate_override(&state, &user, &team, true, body.validate_certs, None)?;
    let source = netbox_source_fields(NetboxFields {
        api_endpoint: &access.api_endpoint,
        validate_certs: body.validate_certs,
        group_by: &body.group_by,
        group_names_raw: body.group_names_raw,
        load_config_context: body.load_config_context,
        max_hosts: body.max_hosts,
        query_filters: &body.query_filters,
        virtual_machines: body.virtual_machines,
    })
    .await?;
    let fetched = fetch_netbox(&state, &source, &access.token).await?;
    let body = fetched.body.clone();
    let report = super::cache::run_blocking(&state, move |_| Ok(preview(&body))).await?;
    Ok(Json(NetboxPreviewResponse {
        host_count: report.host_count,
        groups: report
            .groups
            .into_iter()
            .map(|(name, host_count)| NetboxPreviewGroupResponse { name, host_count })
            .collect(),
        sample_host: report
            .sample_host
            .map(|(name, vars)| NetboxPreviewHostResponse { name, vars }),
        collisions: fetched.collisions,
        dropped_vars: fetched.dropped_vars,
    }))
}

const CONSTRUCTED_PREVIEW_LIST_LIMIT: usize = 200;

pub async fn preview_constructed(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<ConstructedPreviewBody>,
) -> AppResult<Json<ConstructedPreviewResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let response = super::cache::run_blocking(&state, move |state| {
        let db = state.store();
        let current = Some(body.id.as_str()).filter(|id| !id.trim().is_empty());
        validate_constructed_inputs(db, &team, current, &body.input_ids)?;
        let preview = super::cache::constructed_preview(
            db,
            &state.constructed_cache,
            &team,
            &body.input_ids,
            &body.body,
        )?;
        Ok(constructed_preview_response(&preview))
    })
    .await?;
    Ok(Json(response))
}

fn constructed_preview_response(
    preview: &inventory::ConstructedPreview,
) -> ConstructedPreviewResponse {
    let data = &preview.data;
    let groups = constructed_preview_groups(data, &preview.warnings);
    let hosts_truncated = data.hosts.len() > CONSTRUCTED_PREVIEW_LIST_LIMIT;
    let groups_truncated = groups.len() > CONSTRUCTED_PREVIEW_LIST_LIMIT;
    ConstructedPreviewResponse {
        host_count: data.hosts.len(),
        group_count: groups.len(),
        hosts: data
            .hosts
            .iter()
            .take(CONSTRUCTED_PREVIEW_LIST_LIMIT)
            .map(|host| host.name.clone())
            .collect(),
        groups: groups
            .into_iter()
            .take(CONSTRUCTED_PREVIEW_LIST_LIMIT)
            .collect(),
        warnings: preview
            .warnings
            .iter()
            .map(|warning| ConstructedPreviewWarningResponse {
                key: warning.key.to_string(),
                name: warning.name.clone(),
                field: warning.field.to_string(),
            })
            .collect(),
        sample_host: preview
            .sample
            .as_ref()
            .map(|sample| ConstructedPreviewHostResponse {
                name: sample.name.clone(),
                vars: sample
                    .vars
                    .iter()
                    .map(|item| {
                        let masked = item.masked || inventory::looks_secret(&item.name);
                        ConstructedPreviewVarResponse {
                            name: item.name.clone(),
                            value: if masked {
                                MASKED_VALUE.to_string()
                            } else {
                                item.value.clone()
                            },
                            origin: item.origin.clone(),
                            masked,
                        }
                    })
                    .collect(),
            }),
        variables: preview.variables.clone(),
        hosts_truncated,
        groups_truncated,
    }
}

fn constructed_preview_groups(
    data: &InventoryData,
    warnings: &[inventory::PreviewWarning],
) -> Vec<ConstructedPreviewGroupResponse> {
    let counts = group_host_counts(data);
    let mut groups: Vec<ConstructedPreviewGroupResponse> = data
        .groups
        .iter()
        .filter(|group| group.name != "all" && group.name != "ungrouped")
        .map(|group| ConstructedPreviewGroupResponse {
            name: group.name.clone(),
            host_count: counts.get(&group.name).copied().unwrap_or(0),
        })
        .collect();
    for warning in warnings {
        if warning.key != "constructed_preview_empty_group" {
            continue;
        }
        if groups.iter().any(|group| group.name == warning.name) {
            continue;
        }
        groups.push(ConstructedPreviewGroupResponse {
            name: warning.name.clone(),
            host_count: 0,
        });
    }
    groups.sort_by(|left, right| left.name.cmp(&right.name));
    groups
}

pub async fn sync_inventory(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<InventoryDetailResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let (name, sources) = {
        let db = state.store();
        let item = db.inventory(&id)?.ok_or(ApiError::NotFound)?;
        if item.team_id != team {
            return Err(ApiError::NotFound);
        }
        if item.source_kind == "constructed" {
            return Err(ApiError::bad("constructed_inventory_cannot_be_synced"));
        }
        let sources = db.list_inventory_sources(&id)?;
        (item.name, sources)
    };
    let fresh = sync_sources(&state, &team, &user, &id, &name, &sources).await?;
    let collisions: Vec<String> = fresh
        .iter()
        .flat_map(|(_, fetched)| fetched.collisions.clone())
        .collect();
    let dropped_vars: Vec<String> = fresh
        .iter()
        .flat_map(|(_, fetched)| fetched.dropped_vars.clone())
        .collect();
    let bodies: Vec<(String, String, String)> = fresh
        .iter()
        .map(|(source_id, fetched)| {
            (
                source_id.clone(),
                fetched.body.clone(),
                fetched.vars_json.clone(),
            )
        })
        .collect();
    let db = state.store();
    db.sync_inventory_sources(&id, &bodies, user.is_admin, &db::now(), &user.username)?;
    activity::note(
        &state,
        &team,
        &user.username,
        "sync",
        "inventory",
        &id,
        &name,
        "success",
    );
    let db = state.store();
    let item = db.inventory(&id)?.ok_or(ApiError::NotFound)?;
    let mut response = inventory_detail(&state, &item).await?;
    response.collisions = Some(collisions);
    response.dropped_vars = Some(dropped_vars);
    Ok(Json(response))
}

fn project_source_json(project_id: &str, path: &str) -> String {
    #[derive(Serialize)]
    struct ProjectSource {
        project_id: String,
        path: String,
    }
    serde_json::to_string(&ProjectSource {
        project_id: project_id.to_string(),
        path: path.to_string(),
    })
    .unwrap_or_default()
}

fn project_source_paths(source_json: &str) -> AppResult<(String, String)> {
    let source = db::json_object(source_json);
    let project_id = source
        .get("project_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad("the_project_source_is_incomplete"))?;
    let path = source
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad("the_project_source_is_incomplete"))?;
    Ok((project_id.to_string(), path.to_string()))
}

fn refresh_project(state: &Shared, team: &str, source_json: &str) -> AppResult<(String, String)> {
    let (project_id, path) = project_source_paths(source_json)?;
    let project = visible_project(state, &project_id, team)?;
    let root = project_dir(state, &project)?;
    let body = read_project_file(&root, &path)?;
    let vars = inventory::read_inventory_vars(&root, &path);
    Ok((body, inventory::encode_inventory_vars(&vars)))
}

fn stored_netbox(source_json: &str) -> AppResult<StoredNetbox> {
    serde_json::from_str(source_json).map_err(|_| ApiError::bad("the_netbox_source_is_incomplete"))
}

async fn netbox_credential(
    state: &Shared,
    credential_id: &str,
    team_id: &str,
) -> AppResult<(String, String)> {
    let secret = credential_secret(state, credential_id, team_id)?;
    let token = token_from_value(&secret)?;
    let url = secret
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if url.is_empty() {
        return Err(ApiError::bad("netbox_needs_an_address"));
    }
    check_request_endpoint(&url).await.map_err(ApiError::bad)?;
    Ok((token, url))
}

async fn refresh_netbox(
    state: &Shared,
    credential_id: &Option<String>,
    team_id: &str,
    source_json: &str,
) -> AppResult<NetboxResult> {
    let stored = stored_netbox(source_json)?;
    let credential_id = credential_id
        .as_deref()
        .ok_or_else(|| ApiError::bad("netbox_credential_is_required"))?;
    let (token, url) = netbox_credential(state, credential_id, team_id).await?;
    let source = NetboxSource {
        api_endpoint: url,
        validate_certs: stored.validate_certs,
        group_by: stored.group_by,
        group_names_raw: stored.group_names_raw,
        load_config_context: stored.load_config_context,
        max_hosts: stored.max_hosts,
        query: stored.query,
        virtual_machines: stored.virtual_machines,
    };
    fetch_netbox(state, &source, &token).await
}

async fn fetch_netbox(
    state: &Shared,
    source: &NetboxSource,
    token: &str,
) -> AppResult<NetboxResult> {
    let proxy = crate::features::operations::load(state)?.proxy;
    fetch(source, token, &proxy).await.map_err(ApiError::bad)
}

struct NetboxFields<'a> {
    api_endpoint: &'a str,
    validate_certs: bool,
    group_by: &'a [String],
    group_names_raw: bool,
    load_config_context: bool,
    max_hosts: usize,
    query_filters: &'a [String],
    virtual_machines: bool,
}

async fn netbox_config(
    fields: &NetboxFields<'_>,
    query: Vec<(String, String)>,
) -> AppResult<NetboxSource> {
    let endpoint = fields.api_endpoint.trim().trim_end_matches('/').to_string();
    check_request_endpoint(&endpoint)
        .await
        .map_err(ApiError::bad)?;
    if fields.max_hosts == 0 || fields.max_hosts > MAX_HOSTS_LIMIT {
        return Err(ApiError::bad_vars(
            "netbox_host_limit_is_out_of_range",
            [("max", MAX_HOSTS_LIMIT.to_string())],
        ));
    }
    Ok(NetboxSource {
        api_endpoint: endpoint,
        validate_certs: fields.validate_certs,
        group_by: fields
            .group_by
            .iter()
            .flat_map(|item| item.split(','))
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect(),
        group_names_raw: fields.group_names_raw,
        load_config_context: fields.load_config_context,
        max_hosts: fields.max_hosts,
        query,
        virtual_machines: fields.virtual_machines,
    })
}

async fn connection_source(
    api_endpoint: &str,
    token: &str,
    validate_certs: bool,
) -> AppResult<NetboxSource> {
    if !valid_token(token.trim()) {
        return Err(ApiError::bad("the_netbox_token_is_invalid"));
    }
    netbox_config(
        &NetboxFields {
            api_endpoint,
            validate_certs,
            group_by: &[],
            group_names_raw: false,
            load_config_context: false,
            max_hosts: DEFAULT_MAX_HOSTS,
            query_filters: &[],
            virtual_machines: false,
        },
        Vec::new(),
    )
    .await
}

async fn netbox_source_fields(fields: NetboxFields<'_>) -> AppResult<NetboxSource> {
    let query = parse_filters(fields.query_filters).map_err(ApiError::bad)?;
    netbox_config(&fields, query).await
}

struct NetboxAccess {
    credential_id: String,
    token: String,
    api_endpoint: String,
}

async fn netbox_access(
    state: &Shared,
    team: &str,
    credential_id: &str,
    token: &str,
    api_endpoint: &str,
) -> AppResult<NetboxAccess> {
    let credential_id = credential_id.trim();
    if credential_id.is_empty() {
        if !token.trim().is_empty() {
            return Err(ApiError::bad("netbox_token_needs_a_credential"));
        }
        return Err(ApiError::bad("netbox_credential_is_required"));
    }
    let (token, url) = netbox_credential(state, credential_id, team).await?;
    let endpoint = api_endpoint.trim();
    if !endpoint.is_empty() && !endpoint_matches(endpoint, &url) {
        return Err(ApiError::bad("netbox_endpoint_must_match_credential"));
    }
    Ok(NetboxAccess {
        credential_id: credential_id.to_string(),
        token,
        api_endpoint: url,
    })
}

fn endpoint_matches(left: &str, right: &str) -> bool {
    endpoint_key(left) == endpoint_key(right)
}

fn endpoint_key(endpoint: &str) -> String {
    let text = endpoint.trim().trim_end_matches('/');
    let Some((scheme, rest)) = text.split_once("://") else {
        return text.to_ascii_lowercase();
    };
    let scheme = scheme.to_ascii_lowercase();
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let mut authority = authority.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => ":80",
        "https" => ":443",
        _ => "",
    };
    if !default_port.is_empty() && authority.ends_with(default_port) {
        authority.truncate(authority.len() - default_port.len());
    }
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        format!("{scheme}://{authority}")
    } else {
        format!("{scheme}://{authority}/{path}")
    }
}

fn ensure_certificate_override(
    state: &Shared,
    user: &AuthUser,
    team: &str,
    credential_used: bool,
    validate_certs: bool,
    stored: Option<&StoredNetbox>,
) -> AppResult<()> {
    if !credential_used {
        return Ok(());
    }
    let stored_validate_certs = stored.is_none_or(|item| item.validate_certs);
    if validate_certs == stored_validate_certs {
        return Ok(());
    }
    gate(state, user, team, Role::Owner)
}

fn credential_secret(state: &Shared, id: &str, team: &str) -> AppResult<Value> {
    let (blob, kind, credential_team, disabled) = {
        let db = state.store();
        let item = db.credential(id)?.ok_or(ApiError::NotFound)?;
        (item.secret_blob, item.kind, item.team_id, item.disabled)
    };
    if credential_team != team {
        return Err(ApiError::NotFound);
    }
    if kind != "netbox" {
        return Err(ApiError::bad("netbox_credential_has_the_wrong_kind"));
    }
    if disabled {
        return Err(ApiError::bad("netbox_credential_is_disabled"));
    }
    let plain = state.decrypt(&blob)?;
    serde_json::from_str(&plain).map_err(|_| ApiError::bad("the_netbox_credential_is_damaged"))
}

fn token_from_value(value: &Value) -> AppResult<String> {
    let token = value.get("token").and_then(Value::as_str).unwrap_or("");
    if !valid_token(token) {
        return Err(ApiError::bad("the_netbox_token_is_invalid"));
    }
    Ok(token.to_string())
}

const MAX_SOURCES: usize = 8;

struct ResolvedSource {
    name: String,
    kind: String,
    source_json: String,
    body: String,
    credential_id: Option<String>,
    vars_json: String,
}

pub(crate) async fn create_with_sources(
    state: Shared,
    team: String,
    name: String,
    inputs: Vec<SourceInput>,
    admin_saved: bool,
    user: &AuthUser,
) -> AppResult<(StatusCode, Json<InventoryDetailResponse>)> {
    if inputs.len() > MAX_SOURCES {
        return Err(ApiError::bad("at_most_8_sources"));
    }
    let mut resolved = Vec::with_capacity(inputs.len());
    for input in &inputs {
        resolved.push(resolve_source(&state, &team, input, user).await?);
    }
    let inventory_id = Uuid::new_v4().to_string();
    let created_at = db::now();
    let item = Inventory {
        id: inventory_id.clone(),
        team_id: team.clone(),
        name,
        body: String::new(),
        created_at: created_at.clone(),
        source_kind: "ini".into(),
        source_json: "{}".into(),
        credential_id: None,
        last_sync_at: String::new(),
        last_sync_status: String::new(),
        last_sync_by: String::new(),
        vars_json: "[]".into(),
        admin_saved,
    };
    let sources: Vec<db::InventorySource> = resolved
        .iter()
        .enumerate()
        .map(|(position, source)| db::InventorySource {
            id: Uuid::new_v4().to_string(),
            inventory_id: inventory_id.clone(),
            name: source.name.clone(),
            kind: source.kind.clone(),
            source_json: source.source_json.clone(),
            credential_id: source.credential_id.clone(),
            body: source.body.clone(),
            position: position as i64,
            created_at: created_at.clone(),
            vars_json: source.vars_json.clone(),
        })
        .collect();
    let db = state.store();
    db.insert_inventory(&item, &sources, true)?;
    let item = db.inventory(&inventory_id)?.ok_or(ApiError::NotFound)?;
    let response = inventory_detail(&state, &item).await?;
    activity::note(
        &state,
        &team,
        &user.username,
        "create",
        "inventory",
        &item.id,
        &item.name,
        "success",
    );
    Ok((StatusCode::CREATED, Json(response)))
}

pub async fn add_source(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<SourceInput>,
) -> AppResult<Json<InventoryDetailResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let position = {
        let db = state.store();
        let item = db.inventory(&id)?.ok_or(ApiError::NotFound)?;
        if item.team_id != team {
            return Err(ApiError::NotFound);
        }
        if item.source_kind == "constructed" {
            return Err(ApiError::bad("constructed_inventory_has_no_sources"));
        }
        let count = db.list_inventory_sources(&id)?.len();
        if count >= MAX_SOURCES {
            return Err(ApiError::bad("at_most_8_sources"));
        }
        count as i64
    };
    let resolved = resolve_source(&state, &team, &body, &user).await?;
    let source = db::InventorySource {
        id: Uuid::new_v4().to_string(),
        inventory_id: id.clone(),
        name: resolved.name,
        kind: resolved.kind,
        source_json: resolved.source_json,
        credential_id: resolved.credential_id,
        body: resolved.body,
        position,
        created_at: db::now(),
        vars_json: resolved.vars_json,
    };
    let db = state.store();
    db.add_inventory_source(&id, &source, user.is_admin)?;
    let item = db.inventory(&id)?.ok_or(ApiError::NotFound)?;
    let response = inventory_detail(&state, &item).await?;
    activity::note(
        &state,
        &team,
        &user.username,
        "create",
        "inventory_source",
        &source.id,
        &source.name,
        "success",
    );
    Ok(Json(response))
}

pub async fn get_source(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path((inventory_id, source_id)): Path<(String, String)>,
) -> AppResult<Json<SourceDetailResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    let source = owned_source(db, &inventory_id, &source_id, &team)?;
    Ok(Json(SourceDetailResponse {
        id: source.id,
        inventory_id: source.inventory_id,
        name: source.name,
        kind: source.kind,
        source: db::json_object(&source.source_json),
        credential_id: source.credential_id,
        host_count: parse_hosts(&source.body).len(),
        body: source.body,
    }))
}

pub async fn update_source(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path((inventory_id, source_id)): Path<(String, String)>,
    ApiJson(body): ApiJson<SourceUpdate>,
) -> AppResult<Json<InventoryDetailResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let (source, before) = {
        let db = state.store();
        let item = db.inventory(&inventory_id)?.ok_or(ApiError::NotFound)?;
        if item.team_id != team {
            return Err(ApiError::NotFound);
        }
        let source = db.inventory_source(&source_id)?.ok_or(ApiError::NotFound)?;
        if source.inventory_id != inventory_id {
            return Err(ApiError::NotFound);
        }
        let before = inventory_detail(&state, &item).await?.host_count();
        (source, before)
    };
    reject_foreign_fields(&source.kind, &body)?;
    let resolved = match source.kind.as_str() {
        "ini" => resolve_ini_update(&source, &body)?,
        "project" => resolve_project_update(&state, &team, &source, &body)?,
        "netbox" => resolve_netbox_update(&state, &team, &source, &body, &user).await?,
        _ => return Err(ApiError::bad("a_source_is_manual_project_or_netbox")),
    };
    let mut updated = source.clone();
    updated.name = resolved.name;
    updated.source_json = resolved.source_json;
    updated.credential_id = resolved
        .credential_id
        .clone()
        .or_else(|| source.credential_id.clone());
    updated.body = resolved.body;
    updated.vars_json = resolved.vars_json;
    let db = state.store();
    db.update_inventory_source(&updated, user.is_admin)?;
    let item = db.inventory(&inventory_id)?.ok_or(ApiError::NotFound)?;
    let mut response = inventory_detail(&state, &item).await?;
    if source.kind == "project" || source.kind == "netbox" {
        let after = response.host_count();
        response.sync = Some(InventorySyncResponse {
            ok: true,
            before,
            after,
        });
        response.collisions = Some(resolved.collisions);
        response.dropped_vars = Some(resolved.dropped_vars);
    }
    activity::note(
        &state,
        &team,
        &user.username,
        "update",
        "inventory_source",
        &updated.id,
        &updated.name,
        "success",
    );
    Ok(Json(response))
}

pub async fn delete_source(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path((inventory_id, source_id)): Path<(String, String)>,
) -> AppResult<Json<InventoryDetailResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let db = state.store();
    let source = owned_source(db, &inventory_id, &source_id, &team)?;
    db.delete_inventory_source(&source_id, &inventory_id, user.is_admin)?;
    let item = db.inventory(&inventory_id)?.ok_or(ApiError::NotFound)?;
    let response = inventory_detail(&state, &item).await?;
    activity::note(
        &state,
        &team,
        &user.username,
        "delete",
        "inventory_source",
        &source.id,
        &source.name,
        "success",
    );
    Ok(Json(response))
}

pub async fn sync_source(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path((inventory_id, source_id)): Path<(String, String)>,
) -> AppResult<Json<InventoryDetailResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let (name, source) = {
        let db = state.store();
        let source = owned_source(db, &inventory_id, &source_id, &team)?;
        let name = db
            .inventory(&inventory_id)?
            .map(|item| item.name)
            .unwrap_or_default();
        (name, source)
    };
    if !matches!(source.kind.as_str(), "project" | "netbox") {
        return Err(ApiError::bad("this_inventory_has_no_external_source"));
    }
    let fetched = match fetch_inventory_source(&state, &team, &source).await {
        Ok(fetched) => fetched,
        Err(err) => {
            note_sync_failed(&state, &team, &user, &inventory_id, &name);
            return Err(err);
        }
    };
    let db = state.store();
    db.sync_inventory_sources(
        &inventory_id,
        &[(source_id.clone(), fetched.body, fetched.vars_json)],
        user.is_admin,
        &db::now(),
        &user.username,
    )?;
    activity::note(
        &state,
        &team,
        &user.username,
        "sync",
        "inventory",
        &inventory_id,
        &name,
        "success",
    );
    let db = state.store();
    let item = db.inventory(&inventory_id)?.ok_or(ApiError::NotFound)?;
    let mut response = inventory_detail(&state, &item).await?;
    response.collisions = Some(fetched.collisions);
    response.dropped_vars = Some(fetched.dropped_vars);
    Ok(Json(response))
}

async fn sync_sources(
    state: &Shared,
    team: &str,
    user: &AuthUser,
    id: &str,
    name: &str,
    sources: &[InventorySource],
) -> AppResult<Vec<(String, NetboxResult)>> {
    let mut fresh = Vec::new();
    for source in sources {
        if !matches!(source.kind.as_str(), "project" | "netbox") {
            continue;
        }
        match fetch_inventory_source(state, team, source).await {
            Ok(fetched) => fresh.push((source.id.clone(), fetched)),
            Err(err) => {
                note_sync_failed(state, team, user, id, name);
                return Err(err);
            }
        }
    }
    if fresh.is_empty() {
        return Err(ApiError::bad("this_inventory_has_no_external_source"));
    }
    Ok(fresh)
}

async fn fetch_inventory_source(
    state: &Shared,
    team: &str,
    source: &InventorySource,
) -> AppResult<NetboxResult> {
    match source.kind.as_str() {
        "project" => refresh_project(state, team, &source.source_json).map(|(body, vars_json)| {
            NetboxResult {
                body,
                vars_json,
                collisions: Vec::new(),
                dropped_vars: Vec::new(),
            }
        }),
        "netbox" => refresh_netbox(state, &source.credential_id, team, &source.source_json).await,
        _ => Err(ApiError::bad("this_inventory_has_no_external_source")),
    }
}

fn note_sync_failed(state: &Shared, team: &str, user: &AuthUser, inventory_id: &str, name: &str) {
    if let Err(write) = state
        .store()
        .set_inventory_sync_failed(inventory_id, &user.username)
    {
        tracing::warn!(inventory = %inventory_id, error = %write, "sync failure status");
    }
    activity::note(
        state,
        team,
        &user.username,
        "sync",
        "inventory",
        inventory_id,
        name,
        "failed",
    );
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SourceUpdate {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    api_endpoint: Option<String>,
    #[serde(default)]
    credential_id: Option<String>,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    validate_certs: Option<bool>,
    #[serde(default, rename = "ca_file")]
    _ca_file: Option<String>,
    #[serde(default)]
    group_by: Option<Vec<String>>,
    #[serde(default)]
    group_names_raw: Option<bool>,
    #[serde(default)]
    load_config_context: Option<bool>,
    #[serde(default)]
    max_hosts: Option<usize>,
    #[serde(default)]
    query_filters: Option<Vec<String>>,
    #[serde(default)]
    virtual_machines: Option<bool>,
}

struct ResolvedUpdate {
    name: String,
    source_json: String,
    body: String,
    credential_id: Option<String>,
    vars_json: String,
    collisions: Vec<String>,
    dropped_vars: Vec<String>,
}

fn reject_foreign_fields(kind: &str, body: &SourceUpdate) -> AppResult<()> {
    let fields: &[(&str, bool)] = match kind {
        "ini" => &[
            ("project_id", body.project_id.is_some()),
            ("path", body.path.is_some()),
            ("api_endpoint", body.api_endpoint.is_some()),
            ("credential_id", body.credential_id.is_some()),
            ("token", body.token.is_some()),
            ("validate_certs", body.validate_certs.is_some()),
            ("ca_file", body._ca_file.is_some()),
            ("group_by", body.group_by.is_some()),
            ("group_names_raw", body.group_names_raw.is_some()),
            ("load_config_context", body.load_config_context.is_some()),
            ("max_hosts", body.max_hosts.is_some()),
            ("query_filters", body.query_filters.is_some()),
            ("virtual_machines", body.virtual_machines.is_some()),
        ],
        "project" => &[
            ("body", body.body.is_some()),
            ("api_endpoint", body.api_endpoint.is_some()),
            ("credential_id", body.credential_id.is_some()),
            ("token", body.token.is_some()),
            ("validate_certs", body.validate_certs.is_some()),
            ("ca_file", body._ca_file.is_some()),
            ("group_by", body.group_by.is_some()),
            ("group_names_raw", body.group_names_raw.is_some()),
            ("load_config_context", body.load_config_context.is_some()),
            ("max_hosts", body.max_hosts.is_some()),
            ("query_filters", body.query_filters.is_some()),
            ("virtual_machines", body.virtual_machines.is_some()),
        ],
        "netbox" => &[
            ("body", body.body.is_some()),
            ("project_id", body.project_id.is_some()),
            ("path", body.path.is_some()),
        ],
        _ => return Err(ApiError::bad("a_source_is_manual_project_or_netbox")),
    };
    if let Some(&(field, _)) = fields.iter().find(|(_, present)| *present) {
        return Err(ApiError::bad_vars(
            "json_field_is_not_supported",
            [("field", field)],
        ));
    }
    Ok(())
}

fn updated_name(provided: Option<String>, current: &str, fallback: &str) -> AppResult<String> {
    match provided {
        Some(raw) => source_label(&raw, fallback),
        None => Ok(current.to_string()),
    }
}

fn resolve_ini_update(
    source: &db::InventorySource,
    body: &SourceUpdate,
) -> AppResult<ResolvedUpdate> {
    let name = updated_name(body.name.clone(), &source.name, "manual")?;
    let text = match body.body.as_ref() {
        Some(text) => {
            if text.trim().is_empty() {
                return Err(ApiError::bad("the_manual_source_is_empty"));
            }
            check_static_ini(text)?;
            text.clone()
        }
        None => source.body.clone(),
    };
    Ok(ResolvedUpdate {
        name,
        source_json: source.source_json.clone(),
        body: text,
        credential_id: None,
        vars_json: source.vars_json.clone(),
        collisions: Vec::new(),
        dropped_vars: Vec::new(),
    })
}

fn resolve_project_update(
    state: &Shared,
    team: &str,
    source: &db::InventorySource,
    body: &SourceUpdate,
) -> AppResult<ResolvedUpdate> {
    let (current_project_id, current_path) = project_source_paths(&source.source_json)?;
    let project_id = body
        .project_id
        .as_deref()
        .unwrap_or(&current_project_id)
        .trim();
    let path = body.path.as_deref().unwrap_or(&current_path).trim();
    runner::check_relative(path).map_err(ApiError::from)?;
    if path.is_empty() {
        return Err(ApiError::bad("path_is_missing"));
    }
    let project = visible_project(state, project_id, team)?;
    let root = project_dir(state, &project)?;
    let text = read_project_file(&root, path)?;
    let found = classify_inventory(path, &text)
        .ok_or_else(|| ApiError::bad("the_file_is_not_an_inventory"))?;
    if found.format == "plugin" {
        return Err(ApiError::bad("plugin_files_are_not_copied_as_text_add"));
    }
    let name = updated_name(body.name.clone(), &source.name, &file_stem(path))?;
    let vars_json = inventory::encode_inventory_vars(&inventory::read_inventory_vars(&root, path));
    Ok(ResolvedUpdate {
        name,
        source_json: project_source_json(&project.id, path),
        body: text,
        credential_id: None,
        vars_json,
        collisions: Vec::new(),
        dropped_vars: Vec::new(),
    })
}

async fn resolve_netbox_update(
    state: &Shared,
    team: &str,
    source: &db::InventorySource,
    body: &SourceUpdate,
    user: &AuthUser,
) -> AppResult<ResolvedUpdate> {
    let stored = stored_netbox(&source.source_json)?;
    let credential_id = body
        .credential_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .or(source.credential_id.as_deref())
        .unwrap_or("");
    let access = netbox_access(
        state,
        team,
        credential_id,
        body.token.as_deref().unwrap_or(""),
        body.api_endpoint.as_deref().unwrap_or(""),
    )
    .await?;
    let query = match &body.query_filters {
        Some(filters) => parse_filters(filters).map_err(ApiError::bad)?,
        None => stored.query.clone(),
    };
    let validate_certs = body.validate_certs.unwrap_or(stored.validate_certs);
    let parsed = netbox_config(
        &NetboxFields {
            api_endpoint: &access.api_endpoint,
            validate_certs,
            group_by: body.group_by.as_deref().unwrap_or(&stored.group_by),
            group_names_raw: body.group_names_raw.unwrap_or(stored.group_names_raw),
            load_config_context: body
                .load_config_context
                .unwrap_or(stored.load_config_context),
            max_hosts: body.max_hosts.unwrap_or(stored.max_hosts),
            query_filters: &[],
            virtual_machines: body.virtual_machines.unwrap_or(stored.virtual_machines),
        },
        query,
    )
    .await?;
    ensure_certificate_override(state, user, team, true, validate_certs, Some(&stored))?;
    let name = updated_name(body.name.clone(), &source.name, "netbox")?;
    let fetched = fetch_netbox(state, &parsed, &access.token).await?;
    Ok(ResolvedUpdate {
        credential_id: Some(access.credential_id),
        name,
        source_json: source_json_with_collisions(&parsed, &fetched.collisions).to_string(),
        body: fetched.body,
        vars_json: "[]".into(),
        collisions: fetched.collisions,
        dropped_vars: fetched.dropped_vars,
    })
}

fn owned_source(
    db: &dyn Backend,
    inventory_id: &str,
    source_id: &str,
    team: &str,
) -> AppResult<db::InventorySource> {
    let item = db.inventory(inventory_id)?.ok_or(ApiError::NotFound)?;
    if item.team_id != team {
        return Err(ApiError::NotFound);
    }
    let source = db.inventory_source(source_id)?.ok_or(ApiError::NotFound)?;
    if source.inventory_id != inventory_id {
        return Err(ApiError::NotFound);
    }
    Ok(source)
}

async fn resolve_source(
    state: &Shared,
    team: &str,
    input: &SourceInput,
    user: &AuthUser,
) -> AppResult<ResolvedSource> {
    match input.kind.as_str() {
        "ini" => resolve_ini_source(input),
        "project" => resolve_project_source(state, team, input),
        "netbox" => resolve_netbox_source(state, team, input, user).await,
        _ => Err(ApiError::bad("a_source_is_manual_project_or_netbox")),
    }
}

fn resolve_ini_source(input: &SourceInput) -> AppResult<ResolvedSource> {
    if input.body.trim().is_empty() {
        return Err(ApiError::bad("the_manual_source_is_empty"));
    }
    check_static_ini(&input.body)?;
    Ok(ResolvedSource {
        name: source_label(&input.name, "manual")?,
        kind: "ini".into(),
        source_json: "{}".into(),
        body: input.body.clone(),
        credential_id: None,
        vars_json: "[]".into(),
    })
}

fn resolve_project_source(
    state: &Shared,
    team: &str,
    input: &SourceInput,
) -> AppResult<ResolvedSource> {
    let path = input.path.trim();
    runner::check_relative(path).map_err(ApiError::from)?;
    if path.is_empty() {
        return Err(ApiError::bad("path_is_missing"));
    }
    let project = visible_project(state, input.project_id.trim(), team)?;
    let root = project_dir(state, &project)?;
    let text = read_project_file(&root, path)?;
    let found = classify_inventory(path, &text)
        .ok_or_else(|| ApiError::bad("the_file_is_not_an_inventory"))?;
    if found.format == "plugin" {
        return Err(ApiError::bad("plugin_files_are_not_copied_as_text_add"));
    }
    let name = if input.name.trim().is_empty() {
        let stem = file_stem(path);
        if stem.trim().is_empty() {
            "project".into()
        } else {
            stem
        }
    } else {
        require_name(&input.name)?
    };
    let vars_json = inventory::encode_inventory_vars(&inventory::read_inventory_vars(&root, path));
    Ok(ResolvedSource {
        name,
        kind: "project".into(),
        source_json: project_source_json(&project.id, path),
        body: text,
        credential_id: None,
        vars_json,
    })
}

async fn resolve_netbox_source(
    state: &Shared,
    team: &str,
    input: &SourceInput,
    user: &AuthUser,
) -> AppResult<ResolvedSource> {
    let name = source_label(&input.name, "netbox")?;
    let access = netbox_access(
        state,
        team,
        &input.credential_id,
        &input.token,
        &input.api_endpoint,
    )
    .await?;
    ensure_certificate_override(state, user, team, true, input.validate_certs, None)?;
    let parsed = netbox_source_fields(NetboxFields {
        api_endpoint: &access.api_endpoint,
        validate_certs: input.validate_certs,
        group_by: &input.group_by,
        group_names_raw: input.group_names_raw,
        load_config_context: input.load_config_context,
        max_hosts: input.max_hosts,
        query_filters: &input.query_filters,
        virtual_machines: input.virtual_machines,
    })
    .await?;
    let fetched = fetch_netbox(state, &parsed, &access.token).await?;
    Ok(ResolvedSource {
        credential_id: Some(access.credential_id),
        name,
        kind: "netbox".into(),
        source_json: source_json_with_collisions(&parsed, &fetched.collisions).to_string(),
        body: fetched.body,
        vars_json: "[]".into(),
    })
}

fn source_label(raw: &str, fallback: &str) -> AppResult<String> {
    if raw.trim().is_empty() {
        Ok(fallback.to_string())
    } else {
        require_name(raw)
    }
}

fn file_stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(stem, _)| stem.to_string())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| name.to_string())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryBody {
    name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    sources: Vec<crate::features::inventories::SourceInput>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    input_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryUpdateBody {
    name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    input_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentBody {
    pub(super) name: String,
    pub(super) image: String,
    #[serde(default)]
    pub(super) tool: String,
    #[serde(default = "default_pull")]
    pub(super) pull_policy: String,
    #[serde(default)]
    pub(super) network: String,
    #[serde(default)]
    pub(super) description: String,
    #[serde(default)]
    pub(super) scope: Option<String>,
}

fn default_pull() -> String {
    "if_not_present".into()
}
#[derive(Serialize)]
pub(super) struct InventorySourceResponse {
    id: String,
    name: String,
    kind: String,
    source: Value,
    credential_id: Option<String>,
    host_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
}

impl InventorySourceResponse {
    fn summary(source: &InventorySource) -> Self {
        Self {
            id: source.id.clone(),
            name: source.name.clone(),
            kind: source.kind.clone(),
            source: db::json_object(&source.source_json),
            credential_id: source.credential_id.clone(),
            host_count: inventory::parse_hosts(&source.body).len(),
            body: None,
        }
    }

    fn detail(source: &InventorySource) -> Self {
        Self {
            body: Some(source.body.clone()),
            ..Self::summary(source)
        }
    }
}

#[derive(Serialize)]
#[serde(transparent)]
pub(super) struct InventoryListResponse(Vec<InventorySummaryResponse>);

#[derive(Serialize)]
pub(super) struct InventorySummaryResponse {
    id: String,
    team_id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    created_at: String,
    source_kind: String,
    source: Value,
    credential_id: Option<String>,
    source_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    input_ids: Vec<String>,
    sources: Vec<InventorySourceResponse>,
    host_count: usize,
    group_count: usize,
    last_sync_at: String,
    last_sync_status: String,
    last_sync_by: String,
}

#[derive(Serialize)]
pub(crate) struct InventoryDetailResponse {
    id: String,
    team_id: String,
    name: String,
    body: String,
    created_at: String,
    source_kind: String,
    source: Value,
    credential_id: Option<String>,
    source_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    input_ids: Vec<String>,
    sources: Vec<InventorySourceResponse>,
    host_count: usize,
    group_count: usize,
    last_sync_at: String,
    last_sync_status: String,
    last_sync_by: String,
    hosts: Vec<InventoryHost>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sync: Option<InventorySyncResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) collisions: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) dropped_vars: Option<Vec<String>>,
}

#[derive(Serialize)]
pub(crate) struct InventorySyncResponse {
    pub ok: bool,
    pub before: usize,
    pub after: usize,
}

impl InventoryDetailResponse {
    pub(crate) fn host_count(&self) -> usize {
        self.host_count
    }
}

#[derive(Serialize)]
pub(super) struct InventoryHostsResponse {
    id: String,
    total: usize,
    page: usize,
    page_size: usize,
    groups: Vec<String>,
    hosts: Vec<InventoryHost>,
}

#[derive(Serialize)]
pub(super) struct InventoryHostSourceResponse {
    id: Option<String>,
    name: String,
    kind: String,
}

#[derive(Serialize)]
pub(super) struct InventoryHostResponse {
    id: String,
    name: String,
    groups: Vec<String>,
    source: InventoryHostSourceResponse,
    vars: Vec<EffectiveVar>,
    netbox_id: Option<String>,
    netbox_url: Option<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct InventoryHostHistoryResponse {
    pub(super) id: String,
    pub(super) host: String,
    pub(super) total: i64,
    pub(super) page: usize,
    pub(super) page_size: usize,
    pub(super) entries: Vec<db::HostHistoryEntry>,
}

#[derive(Serialize)]
pub(super) struct InventoryGroupsResponse {
    id: String,
    total: usize,
    page: usize,
    page_size: usize,
    groups: Vec<InventoryGroupEntryResponse>,
}

#[derive(Serialize)]
struct InventoryGroupEntryResponse {
    name: String,
    host_count: usize,
    children: Vec<String>,
    vars: BTreeMap<String, String>,
}

#[derive(Serialize)]
pub(super) struct InventoryGroupResponse {
    id: String,
    name: String,
    children: Vec<String>,
    children_total: usize,
    children_matching: usize,
    children_page: usize,
    children_page_size: usize,
    group_total: usize,
    parents: Vec<String>,
    vars: BTreeMap<String, String>,
    effective_vars: Vec<EffectiveVar>,
    host_count: usize,
    total: usize,
    page: usize,
    page_size: usize,
    hosts: Vec<InventoryHost>,
}

#[derive(Serialize)]
#[serde(transparent)]
pub(super) struct EnvironmentListResponse(Vec<Environment>);

pub async fn list_inventories(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<Json<InventoryListResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    let items = db.list_inventories(&team)?;
    let mut rows = Vec::with_capacity(items.len());
    for item in &items {
        rows.push(inventory_summary(&state, item).await?);
    }
    Ok(Json(InventoryListResponse(rows)))
}

pub async fn get_inventory(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<InventorySummaryResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    let item = visible_inventory(db, &id, &team)?;
    Ok(Json(inventory_summary(&state, &item).await?))
}

const HOST_PAGE_SIZE: usize = 50;
const HOST_PAGE_SIZE_MAX: usize = 200;

#[derive(Deserialize, Default)]
pub struct HostQuery {
    #[serde(default)]
    page: Option<usize>,
    #[serde(default)]
    page_size: Option<usize>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    offset: Option<usize>,
    #[serde(default)]
    search: String,
    #[serde(default)]
    group: String,
    #[serde(default)]
    sort: String,
    #[serde(default)]
    children_page: Option<usize>,
    #[serde(default)]
    children_page_size: Option<usize>,
    #[serde(default)]
    children_search: String,
}

pub async fn list_inventory_hosts(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
    Query(query): Query<HostQuery>,
) -> AppResult<Json<InventoryHostsResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    let item = visible_inventory(db, &id, &team)?;
    let data = inventory::inventory_data(&state, item.clone()).await?;
    let groups = group_names(&data);
    let needle = query.search.trim().to_lowercase();
    let group = query.group.trim().to_lowercase();
    let shown: Vec<_> = data
        .hosts
        .iter()
        .filter(|host| matches_host(host, &needle, &group))
        .cloned()
        .collect();
    let page = page_hosts(shown, &query);
    Ok(Json(InventoryHostsResponse {
        id: item.id,
        total: page.total,
        page: page.page,
        page_size: page.page_size,
        groups,
        hosts: page.hosts,
    }))
}

struct HostPage {
    total: usize,
    page: usize,
    page_size: usize,
    hosts: Vec<InventoryHost>,
}

struct ChildPage {
    matching: usize,
    page: usize,
    page_size: usize,
    children: Vec<String>,
}

fn page_children(children: &[String], query: &HostQuery) -> ChildPage {
    let needle = query.children_search.trim().to_lowercase();
    let matching: Vec<&String> = children
        .iter()
        .filter(|child| needle.is_empty() || child.to_lowercase().contains(&needle))
        .collect();
    let page_size = query
        .children_page_size
        .unwrap_or(HOST_PAGE_SIZE)
        .clamp(1, HOST_PAGE_SIZE_MAX);
    let offset = query
        .children_page
        .unwrap_or(1)
        .saturating_sub(1)
        .saturating_mul(page_size);
    ChildPage {
        matching: matching.len(),
        page: offset / page_size + 1,
        page_size,
        children: matching
            .into_iter()
            .skip(offset)
            .take(page_size)
            .cloned()
            .collect(),
    }
}

fn page_hosts(mut hosts: Vec<InventoryHost>, query: &HostQuery) -> HostPage {
    sort_hosts(&mut hosts, &query.sort);
    let total = hosts.len();
    let page_size = query
        .page_size
        .or(query.limit)
        .unwrap_or(HOST_PAGE_SIZE)
        .clamp(1, HOST_PAGE_SIZE_MAX);
    let offset = query.offset.unwrap_or_else(|| {
        query
            .page
            .unwrap_or(1)
            .saturating_sub(1)
            .saturating_mul(page_size)
    });
    let page = offset / page_size + 1;
    let hosts = hosts.into_iter().skip(offset).take(page_size).collect();
    HostPage {
        total,
        page,
        page_size,
        hosts,
    }
}

pub async fn get_inventory_host(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path((id, name)): Path<(String, String)>,
) -> AppResult<Json<InventoryHostResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    let item = visible_inventory(db, &id, &team)?;
    let sources = db.list_inventory_sources(&item.id)?;
    let data = inventory::inventory_data(&state, item.clone()).await?;
    let Some(host) = data.hosts.iter().find(|host| host.name == name) else {
        return Err(ApiError::NotFound);
    };
    let vars = inventory::effective_vars(&data, &name);
    let netbox_id = vars
        .iter()
        .find(|item| item.name == "netbox_id")
        .map(|item| item.value.clone());
    let netbox_type = vars
        .iter()
        .find(|item| item.name == "netbox_type")
        .map(|item| item.value.clone());
    let source = host_source(&sources, &name);
    let source_response = match source {
        Some(source) => InventoryHostSourceResponse {
            id: Some(source.id.clone()),
            name: source.name.clone(),
            kind: source.kind.clone(),
        },
        None => InventoryHostSourceResponse {
            id: None,
            name: item.name.clone(),
            kind: item.source_kind.clone(),
        },
    };
    Ok(Json(InventoryHostResponse {
        id: item.id,
        name: host.name.clone(),
        groups: inventory::host_groups(&data, &name),
        source: source_response,
        vars,
        netbox_url: netbox_url(
            &state,
            db,
            source,
            netbox_id.as_deref(),
            netbox_type.as_deref(),
        ),
        netbox_id,
    }))
}

pub async fn get_inventory_host_history(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path((id, name)): Path<(String, String)>,
    Query(query): Query<HostQuery>,
) -> AppResult<Json<InventoryHostHistoryResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    let item = visible_inventory(db, &id, &team)?;
    let data = inventory::inventory_data(&state, item.clone()).await?;
    if !data.hosts.iter().any(|host| host.name == name) {
        return Err(ApiError::NotFound);
    }
    let page_size = query.page_size.or(query.limit).unwrap_or(20).clamp(1, 100);
    let offset = query
        .offset
        .unwrap_or_else(|| query.page.unwrap_or(1).saturating_sub(1) * page_size);
    let page = offset / page_size + 1;
    let limit = i64::try_from(page_size).unwrap_or(i64::MAX);
    let offset = i64::try_from(offset).unwrap_or(i64::MAX);
    let (entries, total) = db.host_history(&team, &item.id, &name, limit, offset)?;
    Ok(Json(InventoryHostHistoryResponse {
        id: item.id,
        host: name,
        total,
        page,
        page_size,
        entries,
    }))
}

pub async fn list_inventory_groups(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
    Query(query): Query<HostQuery>,
) -> AppResult<Json<InventoryGroupsResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    let item = visible_inventory(db, &id, &team)?;
    let data = inventory::inventory_data(&state, item.clone()).await?;
    let counts = group_host_counts(&data);
    let needle = query.search.trim().to_lowercase();
    let matching: Vec<InventoryGroupEntryResponse> = data
        .groups
        .iter()
        .filter(|group| needle.is_empty() || group.name.to_lowercase().contains(&needle))
        .map(|group| InventoryGroupEntryResponse {
            name: group.name.clone(),
            host_count: if group.name == "all" {
                data.hosts.len()
            } else {
                counts.get(&group.name).copied().unwrap_or(0)
            },
            children: group.children.clone(),
            vars: group.vars.clone(),
        })
        .collect();
    let total = matching.len();
    let page_size = query
        .page_size
        .or(query.limit)
        .unwrap_or(HOST_PAGE_SIZE)
        .clamp(1, HOST_PAGE_SIZE_MAX);
    let offset = query.offset.unwrap_or_else(|| {
        query
            .page
            .unwrap_or(1)
            .saturating_sub(1)
            .saturating_mul(page_size)
    });
    let page = offset / page_size + 1;
    let groups = matching.into_iter().skip(offset).take(page_size).collect();
    Ok(Json(InventoryGroupsResponse {
        id: item.id,
        total,
        page,
        page_size,
        groups,
    }))
}

pub async fn get_inventory_group(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path((id, name)): Path<(String, String)>,
    Query(query): Query<HostQuery>,
) -> AppResult<Json<InventoryGroupResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    let item = visible_inventory(db, &id, &team)?;
    let data = inventory::inventory_data(&state, item.clone()).await?;
    let Some(group) = data.groups.iter().find(|group| group.name == name).cloned() else {
        return Err(ApiError::NotFound);
    };
    let hosts: Vec<InventoryHost> = inventory::group_hosts(&data, &name)
        .into_iter()
        .cloned()
        .collect();
    let needle = query.search.trim().to_lowercase();
    let shown: Vec<_> = hosts
        .into_iter()
        .filter(|host| matches_host(host, &needle, ""))
        .collect();
    let page = page_hosts(shown, &query);
    let child_page = page_children(&group.children, &query);
    let group_total = data.groups.len();
    let parents: Vec<String> = data
        .groups
        .iter()
        .filter(|item| item.children.iter().any(|child| child == &name))
        .map(|item| item.name.clone())
        .collect();
    Ok(Json(InventoryGroupResponse {
        id: item.id,
        name: group.name,
        children_total: group.children.len(),
        children: child_page.children,
        children_matching: child_page.matching,
        children_page: child_page.page,
        children_page_size: child_page.page_size,
        group_total,
        parents,
        effective_vars: inventory::effective_group_vars(&data, &name),
        vars: group.vars,
        host_count: page.total,
        total: page.total,
        page: page.page,
        page_size: page.page_size,
        hosts: page.hosts,
    }))
}

fn visible_inventory(db: &dyn Backend, id: &str, team: &str) -> AppResult<Inventory> {
    let item = db.inventory(id)?.ok_or(ApiError::NotFound)?;
    if item.team_id != team {
        return Err(ApiError::NotFound);
    }
    Ok(item)
}

fn group_names(data: &InventoryData) -> Vec<String> {
    data.groups
        .iter()
        .map(|group| group.name.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn group_parents(data: &InventoryData) -> BTreeMap<&str, Vec<&str>> {
    let mut parents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for group in &data.groups {
        for child in &group.children {
            parents
                .entry(child.as_str())
                .or_default()
                .push(group.name.as_str());
        }
    }
    parents
}

fn group_count(data: &InventoryData) -> usize {
    let parents = group_parents(data);
    let mut with_hosts: BTreeSet<&str> = BTreeSet::new();
    for host in &data.hosts {
        for group in &host.groups {
            with_hosts.insert(group.as_str());
        }
    }
    let mut pending: Vec<&str> = with_hosts.iter().copied().collect();
    while let Some(name) = pending.pop() {
        if let Some(items) = parents.get(name) {
            for parent in items {
                if with_hosts.insert(*parent) {
                    pending.push(*parent);
                }
            }
        }
    }
    data.groups
        .iter()
        .filter(|group| group.name != "all" && group.name != "ungrouped")
        .filter(|group| with_hosts.contains(group.name.as_str()))
        .count()
}

fn group_host_counts(data: &InventoryData) -> BTreeMap<String, usize> {
    let parents = group_parents(data);
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for host in &data.hosts {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut pending: Vec<&str> = host.groups.iter().map(String::as_str).collect();
        while let Some(name) = pending.pop() {
            if !seen.insert(name) {
                continue;
            }
            if let Some(items) = parents.get(name) {
                pending.extend(items.iter().copied());
            }
        }
        for name in seen {
            *counts.entry(name.to_string()).or_default() += 1;
        }
    }
    counts
}

fn host_source<'a>(sources: &'a [InventorySource], name: &str) -> Option<&'a InventorySource> {
    sources.iter().rev().find(|source| {
        inventory::parse_hosts(&source.body)
            .iter()
            .any(|host| host.name == name)
    })
}

fn netbox_url(
    state: &Shared,
    db: &dyn Backend,
    source: Option<&InventorySource>,
    netbox_id: Option<&str>,
    netbox_type: Option<&str>,
) -> Option<String> {
    let source = source.filter(|item| item.kind == "netbox")?;
    let id = netbox_id?;
    if !id.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let path = match netbox_type? {
        "device" => "dcim/devices",
        "virtual_machine" => "virtualization/virtual-machines",
        _ => return None,
    };
    let credential_id = source.credential_id.as_deref()?;
    let credential = db.credential(credential_id).ok()??;
    let plain = state.decrypt(&credential.secret_blob).ok()?;
    let value: Value = serde_json::from_str(&plain).ok()?;
    let endpoint = value
        .get("url")
        .and_then(Value::as_str)?
        .trim_end_matches('/');
    if endpoint.is_empty() {
        return None;
    }
    Some(format!("{endpoint}/{path}/{id}/"))
}

fn matches_host(
    host: &crate::features::inventories::InventoryHost,
    needle: &str,
    group: &str,
) -> bool {
    if !group.is_empty() && !host.groups.iter().any(|item| item.to_lowercase() == group) {
        return false;
    }
    needle.is_empty()
        || host.name.to_lowercase().contains(needle)
        || host
            .groups
            .iter()
            .any(|item| item.to_lowercase().contains(needle))
        || host.vars.iter().any(|(key, value)| {
            key.to_lowercase().contains(needle) || value.to_lowercase().contains(needle)
        })
}

fn sort_hosts(hosts: &mut [crate::features::inventories::InventoryHost], sort: &str) {
    let (field, reverse) = match sort.trim().strip_prefix('-') {
        Some(field) => (field, true),
        None => (sort.trim(), false),
    };
    hosts.sort_by(|left, right| {
        let key = |host: &crate::features::inventories::InventoryHost| match field {
            "address" => host
                .vars
                .get("ansible_host")
                .cloned()
                .unwrap_or_default()
                .to_lowercase(),
            "groups" => host.groups.join(",").to_lowercase(),
            _ => host.name.to_lowercase(),
        };
        let order = key(left)
            .cmp(&key(right))
            .then_with(|| left.name.cmp(&right.name));
        if reverse {
            order.reverse()
        } else {
            order
        }
    });
}

pub async fn update_inventory(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<InventoryUpdateBody>,
) -> AppResult<Json<InventoryDetailResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let name = require_name(&body.name)?;
    let db = state.store();
    let existing = db.inventory(&id)?.ok_or(ApiError::NotFound)?;
    if existing.team_id != team {
        return Err(ApiError::NotFound);
    }
    if existing.source_kind == "constructed" {
        return update_constructed(&state, &team, &user, &existing, name, &body).await;
    }
    if body.kind == "constructed" || !body.input_ids.is_empty() {
        return Err(ApiError::bad_vars(
            "inventory_kind_cannot_change",
            [("field", "kind")],
        ));
    }
    let sources = db.list_inventory_sources(&id)?;
    if !body.body.trim().is_empty() {
        if sources.len() > 1 {
            return Err(ApiError::bad(
                "this_inventory_has_several_sources_edit_the_text",
            ));
        }
        if let Some(source) = sources.first() {
            if source.kind != "ini" {
                return Err(ApiError::bad("this_source_comes_from_a_project_or_from"));
            }
        }
    }
    check_static_ini(&body.body)?;
    db.update_inventory(&id, &team, &name, &existing.body)?;
    if !body.body.trim().is_empty() {
        if let Some(source) = sources.first() {
            db.set_inventory_source_body(&source.id, &body.body)?;
            db.refresh_inventory_summary(&id)?;
        } else {
            db.set_inventory_body(&id, &team, &body.body)?;
        }
    }
    db.set_inventory_admin_saved(&id, user.is_admin)?;
    let item = db.inventory(&id)?.ok_or(ApiError::NotFound)?;
    let response = inventory_detail(&state, &item).await?;
    activity::note(
        &state,
        &team,
        &user.username,
        "update",
        "inventory",
        &item.id,
        &item.name,
        "success",
    );
    Ok(Json(response))
}

pub async fn create_inventory(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<InventoryBody>,
) -> AppResult<(StatusCode, Json<InventoryDetailResponse>)> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let name = require_name(&body.name)?;
    if body.kind == "constructed" || !body.input_ids.is_empty() {
        if !body.sources.is_empty() {
            return Err(ApiError::bad_vars(
                "constructed_inventory_has_no_sources",
                [("field", "sources")],
            ));
        }
        if !body.kind.is_empty() && body.kind != "constructed" {
            return Err(ApiError::bad_vars(
                "inventory_kind_is_unknown",
                [("field", "kind")],
            ));
        }
        return create_constructed(&state, &team, name, &body.body, &body.input_ids, &user).await;
    }
    if !body.kind.is_empty() {
        return Err(ApiError::bad_vars(
            "inventory_kind_is_unknown",
            [("field", "kind")],
        ));
    }
    if !body.sources.is_empty() {
        return crate::features::inventories::create_with_sources(
            state,
            team,
            name,
            body.sources,
            user.is_admin,
            &user,
        )
        .await;
    }
    check_static_ini(&body.body)?;
    let item = new_static_inventory(&team, name, &body.body, user.is_admin);
    let sources = static_sources(&item, &body.body);
    let db = state.store();
    db.insert_inventory(&item, &sources, false)?;
    let response = inventory_detail(&state, &item).await?;
    activity::note(
        &state,
        &team,
        &user.username,
        "create",
        "inventory",
        &item.id,
        &item.name,
        "success",
    );
    Ok((StatusCode::CREATED, Json(response)))
}

fn validate_constructed_inputs(
    c: &dyn Backend,
    team: &str,
    current: Option<&str>,
    input_ids: &[String],
) -> AppResult<()> {
    if input_ids.is_empty() {
        return Err(ApiError::bad_vars(
            "constructed_inventory_needs_an_input",
            [("field", "input_ids".to_string())],
        ));
    }
    if input_ids.len() > inventory::MAX_CONSTRUCTED_INPUTS {
        return Err(ApiError::bad_vars(
            "constructed_inventory_has_too_many_inputs",
            [
                ("max", inventory::MAX_CONSTRUCTED_INPUTS.to_string()),
                ("field", "input_ids".to_string()),
            ],
        ));
    }
    let mut seen = BTreeSet::new();
    for id in input_ids {
        if !seen.insert(id.as_str()) {
            return Err(ApiError::bad_vars(
                "constructed_inventory_input_is_repeated",
                [("id", id.clone()), ("field", "input_ids".to_string())],
            ));
        }
        if current == Some(id.as_str()) {
            return Err(ApiError::bad_vars(
                "constructed_inventory_input_is_the_inventory_itself",
                [("field", "input_ids".to_string())],
            ));
        }
        let input = c.inventory(id)?.ok_or_else(|| {
            ApiError::bad_vars(
                "constructed_inventory_input_is_missing",
                [("id", id.clone()), ("field", "input_ids".to_string())],
            )
        })?;
        if input.team_id != team {
            return Err(ApiError::bad_vars(
                "constructed_inventory_input_is_missing",
                [("id", id.clone()), ("field", "input_ids".to_string())],
            ));
        }
        if input.source_kind == "constructed" {
            return Err(ApiError::bad_vars(
                "constructed_inventory_input_is_constructed",
                [("name", input.name), ("field", "input_ids".to_string())],
            ));
        }
    }
    Ok(())
}

async fn create_constructed(
    state: &Shared,
    team: &str,
    name: String,
    body: &str,
    input_ids: &[String],
    user: &AuthUser,
) -> AppResult<(StatusCode, Json<InventoryDetailResponse>)> {
    inventory::parse_constructed_config(body)?;
    let db = state.store();
    validate_constructed_inputs(db, team, None, input_ids)?;
    let item = Inventory {
        id: Uuid::new_v4().to_string(),
        team_id: team.to_string(),
        name,
        body: body.to_string(),
        created_at: db::now(),
        source_kind: "constructed".into(),
        source_json: "{}".into(),
        credential_id: None,
        last_sync_at: String::new(),
        last_sync_status: String::new(),
        last_sync_by: String::new(),
        vars_json: "[]".into(),
        admin_saved: user.is_admin,
    };
    db.insert_inventory(&item, &[], false)?;
    db.set_constructed_inputs(&item.id, input_ids)?;
    let item = db.inventory(&item.id)?.ok_or(ApiError::NotFound)?;
    let response = inventory_detail(state, &item).await?;
    activity::note(
        state,
        team,
        &user.username,
        "create",
        "inventory",
        &item.id,
        &item.name,
        "success",
    );
    Ok((StatusCode::CREATED, Json(response)))
}

async fn update_constructed(
    state: &Shared,
    team: &str,
    user: &AuthUser,
    existing: &Inventory,
    name: String,
    body: &InventoryUpdateBody,
) -> AppResult<Json<InventoryDetailResponse>> {
    inventory::parse_constructed_config(&body.body)?;
    let db = state.store();
    validate_constructed_inputs(db, team, Some(&existing.id), &body.input_ids)?;
    db.update_inventory(&existing.id, team, &name, &body.body)?;
    db.set_constructed_inputs(&existing.id, &body.input_ids)?;
    db.set_inventory_admin_saved(&existing.id, user.is_admin)?;
    let item = db.inventory(&existing.id)?.ok_or(ApiError::NotFound)?;
    let response = inventory_detail(state, &item).await?;
    activity::note(
        state,
        team,
        &user.username,
        "update",
        "inventory",
        &item.id,
        &item.name,
        "success",
    );
    Ok(Json(response))
}

fn new_static_inventory(team: &str, name: String, body: &str, is_admin: bool) -> Inventory {
    Inventory {
        id: Uuid::new_v4().to_string(),
        team_id: team.to_string(),
        name,
        body: body.to_string(),
        created_at: db::now(),
        source_kind: "ini".into(),
        source_json: "{}".into(),
        credential_id: None,
        last_sync_at: String::new(),
        last_sync_status: String::new(),
        last_sync_by: String::new(),
        vars_json: "[]".into(),
        admin_saved: is_admin,
    }
}

fn static_sources(item: &Inventory, body: &str) -> Vec<InventorySource> {
    let source = if body.trim().is_empty() {
        None
    } else {
        Some(InventorySource {
            id: Uuid::new_v4().to_string(),
            inventory_id: item.id.clone(),
            name: "manual".into(),
            kind: "ini".into(),
            source_json: "{}".into(),
            credential_id: None,
            body: body.to_string(),
            position: 0,
            created_at: item.created_at.clone(),
            vars_json: "[]".into(),
        })
    };
    source.into_iter().collect()
}

async fn inventory_summary(
    state: &Shared,
    item: &Inventory,
) -> AppResult<InventorySummaryResponse> {
    let item = item.clone();
    super::cache::run_blocking_unbounded(state, move |state| {
        inventory_summary_blocking(state.store(), &state.constructed_cache, &item)
    })
    .await
}

fn inventory_summary_blocking(
    c: &dyn Backend,
    cache: &inventory::ConstructedCache,
    item: &Inventory,
) -> AppResult<InventorySummaryResponse> {
    let sources = c.list_inventory_sources(&item.id)?;
    let (host_count, groups) = summary_counts(c, cache, item)?;
    Ok(InventorySummaryResponse {
        id: item.id.clone(),
        team_id: item.team_id.clone(),
        name: item.name.clone(),
        body: (item.source_kind == "constructed").then(|| item.body.clone()),
        created_at: item.created_at.clone(),
        source_kind: item.source_kind.clone(),
        source: db::json_object(&item.source_json),
        credential_id: item.credential_id.clone(),
        source_count: sources.len(),
        input_ids: c.constructed_inputs(&item.id)?,
        sources: sources
            .iter()
            .map(InventorySourceResponse::summary)
            .collect(),
        host_count,
        group_count: groups,
        last_sync_at: item.last_sync_at.clone(),
        last_sync_status: item.last_sync_status.clone(),
        last_sync_by: item.last_sync_by.clone(),
    })
}

fn summary_counts(
    c: &dyn Backend,
    cache: &inventory::ConstructedCache,
    item: &Inventory,
) -> AppResult<(usize, usize)> {
    if item.source_kind == "constructed" {
        if let Some(counts) = super::cache::constructed_counts(c, cache, item)? {
            return Ok(counts);
        }
        let data = super::cache::constructed_data(c, cache, item)?;
        return Ok((data.hosts.len(), group_count(&data)));
    }
    let data = super::service::inventory_data(c, item)?;
    Ok((data.hosts.len(), group_count(&data)))
}

pub(crate) async fn inventory_detail(
    state: &Shared,
    item: &Inventory,
) -> AppResult<InventoryDetailResponse> {
    let item = item.clone();
    super::cache::run_blocking_unbounded(state, move |state| {
        inventory_detail_blocking(state.store(), &state.constructed_cache, &item)
    })
    .await
}

fn inventory_detail_blocking(
    c: &dyn Backend,
    cache: &inventory::ConstructedCache,
    item: &Inventory,
) -> AppResult<InventoryDetailResponse> {
    let sources = c.list_inventory_sources(&item.id)?;
    let data = if item.source_kind == "constructed" {
        super::cache::constructed_data(c, cache, item)?
    } else {
        std::sync::Arc::new(super::service::inventory_data(c, item)?)
    };
    Ok(InventoryDetailResponse {
        id: item.id.clone(),
        team_id: item.team_id.clone(),
        name: item.name.clone(),
        body: item.body.clone(),
        created_at: item.created_at.clone(),
        source_kind: item.source_kind.clone(),
        source: db::json_object(&item.source_json),
        credential_id: item.credential_id.clone(),
        source_count: sources.len(),
        input_ids: c.constructed_inputs(&item.id)?,
        sources: sources
            .iter()
            .map(InventorySourceResponse::detail)
            .collect(),
        host_count: data.hosts.len(),
        group_count: group_count(&data),
        last_sync_at: item.last_sync_at.clone(),
        last_sync_status: item.last_sync_status.clone(),
        last_sync_by: item.last_sync_by.clone(),
        hosts: data.hosts.clone(),
        sync: None,
        collisions: None,
        dropped_vars: None,
    })
}

pub async fn delete_inventory(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<axum::response::Response> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let db = state.store();
    let name = db
        .inventory(&id)?
        .filter(|item| item.team_id == team)
        .map(|item| item.name)
        .unwrap_or_default();
    let mut names = db.templates_using_inventory(&id, &team)?;
    names.extend(db.workflows_using_inventory(&id, &team)?);
    names.extend(db.constructed_using_inventory(&id, &team)?);
    if !names.is_empty() {
        return Err(ApiError::conflict_vars(
            "inventory_is_in_use",
            [("names", names.join(", "))],
        ));
    }
    db.delete_inventory(&id, &team)?;
    let cache = state.cfg.data_dir.join("cache").join(&team);
    if let Ok(dir) = runner::fact_cache_dir(&cache, &id) {
        match fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(inventory = %id, error = %err, "fact cache removal");
            }
        }
    }
    if !name.is_empty() {
        activity::note(
            &state,
            &team,
            &user.username,
            "delete",
            "inventory",
            &id,
            &name,
            "success",
        );
    }
    Ok(no_content())
}

pub async fn list_environments(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<Json<EnvironmentListResponse>> {
    let team_id = team_header(&headers)?;
    gate(&state, &user, &team_id, Role::Viewer)?;
    let db = state.store();
    Ok(Json(EnvironmentListResponse(
        db.list_environments(&team_id)?,
    )))
}

fn environment_scope(raw: Option<&str>, fallback: &str) -> AppResult<String> {
    let raw = raw.unwrap_or("").trim();
    let scope = if raw.is_empty() { fallback } else { raw };
    match scope {
        "team" | "organization" | "global" => Ok(scope.to_string()),
        _ => Err(ApiError::bad("scope_is_team_organization_or_global")),
    }
}

fn may_manage_environment(user: &AuthUser, scope: &str) -> bool {
    user.is_admin || matches!(scope, "team" | "organization")
}

fn apply_environment_scope(item: &mut Environment, scope: &str, team: &db::Team) -> AppResult<()> {
    match scope {
        "team" => {
            item.team_id = Some(team.id.clone());
            item.organization_id = None;
        }
        "organization" => {
            if team.organization_id.is_empty() {
                return Err(ApiError::bad("organization_is_missing"));
            }
            item.team_id = None;
            item.organization_id = Some(team.organization_id.clone());
        }
        "global" => {
            item.team_id = None;
            item.organization_id = None;
        }
        _ => {
            return Err(ApiError::bad("scope_is_team_organization_or_global"));
        }
    }
    Ok(())
}

fn visible_environment(db: &dyn Backend, id: &str, team: &db::Team) -> AppResult<Environment> {
    let item = db.environment(id)?.ok_or(ApiError::NotFound)?;
    if !db::environment_visible(&item, team) {
        return Err(ApiError::NotFound);
    }
    Ok(item)
}

pub(super) fn environment_fields(
    user: &AuthUser,
    body: &EnvironmentBody,
    existing: Option<&Environment>,
) -> AppResult<(String, String, String, String, String, String)> {
    let legacy_unchanged = existing.is_some_and(|item| {
        item.tool == "any" && body.tool == "any" && item.image == body.image.trim()
    });
    if !legacy_unchanged && !matches!(body.tool.as_str(), "ansible" | "opentofu" | "shell") {
        return Err(ApiError::bad("choose_a_tool_for_the_environment"));
    }
    if !matches!(
        body.pull_policy.as_str(),
        "if_not_present" | "always" | "never"
    ) {
        return Err(ApiError::bad("pull_policy_is_if_not_present_always_or"));
    }
    let image = body.image.trim();
    if !runner::valid_image(image) {
        return Err(ApiError::bad_vars(
            "image_is_not_a_reference",
            [("field", "image")],
        ));
    }
    let network = body.network.trim();
    if !runner::valid_network(network) {
        return Err(ApiError::bad("the_network_name_is_invalid"));
    }
    if runner::privileged_network(network) && !user.is_admin {
        return Err(ApiError::Forbidden);
    }
    Ok((
        require_name(&body.name)?,
        image.to_string(),
        body.pull_policy.clone(),
        network.to_string(),
        require_description(&body.description)?,
        body.tool.clone(),
    ))
}

pub async fn create_environment(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<EnvironmentBody>,
) -> AppResult<(StatusCode, Json<Environment>)> {
    let team_id = team_header(&headers)?;
    gate(&state, &user, &team_id, Role::Owner)?;
    let (name, image, pull_policy, network, description, tool) =
        environment_fields(&user, &body, None)?;
    let scope = environment_scope(body.scope.as_deref(), "team")?;
    if !may_manage_environment(&user, &scope) {
        return Err(ApiError::Forbidden);
    }
    let db = state.store();
    let team = db.team_by_id(&team_id)?.ok_or(ApiError::NotFound)?;
    let mut item = Environment {
        id: Uuid::new_v4().to_string(),
        team_id: None,
        organization_id: None,
        name,
        tool,
        image,
        pull_policy,
        network,
        description,
        created_at: db::now(),
        scope: String::new(),
        organization_name: String::new(),
        team_name: String::new(),
    };
    apply_environment_scope(&mut item, &scope, &team)?;
    db.insert_environment(&item)?;
    let stored = db.environment(&item.id)?.ok_or(ApiError::NotFound)?;
    activity::note(
        &state,
        &team_id,
        &user.username,
        "create",
        "environment",
        &stored.id,
        &stored.name,
        "success",
    );
    Ok((StatusCode::CREATED, Json(stored)))
}

pub async fn get_environment(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<Environment>> {
    let team_id = team_header(&headers)?;
    gate(&state, &user, &team_id, Role::Viewer)?;
    let db = state.store();
    let team = db.team_by_id(&team_id)?.ok_or(ApiError::NotFound)?;
    let item = visible_environment(db, &id, &team)?;
    Ok(Json(item))
}

pub async fn update_environment(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<EnvironmentBody>,
) -> AppResult<Json<Environment>> {
    let team_id = team_header(&headers)?;
    gate(&state, &user, &team_id, Role::Owner)?;
    let db = state.store();
    let team = db.team_by_id(&team_id)?.ok_or(ApiError::NotFound)?;
    let mut item = visible_environment(db, &id, &team)?;
    let (name, image, pull_policy, network, description, tool) =
        environment_fields(&user, &body, Some(&item))?;
    let scope = environment_scope(body.scope.as_deref(), &item.scope)?;
    if !may_manage_environment(&user, &item.scope) || !may_manage_environment(&user, &scope) {
        return Err(ApiError::Forbidden);
    }
    item.name = name;
    item.image = image;
    item.tool = tool;
    item.pull_policy = pull_policy;
    item.network = network;
    item.description = description;
    apply_environment_scope(&mut item, &scope, &team)?;
    db.update_environment(&item)?;
    let stored = db.environment(&item.id)?.ok_or(ApiError::NotFound)?;
    activity::note(
        &state,
        &team_id,
        &user.username,
        "update",
        "environment",
        &stored.id,
        &stored.name,
        "success",
    );
    Ok(Json(stored))
}

pub async fn delete_environment(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<axum::response::Response> {
    let team_id = team_header(&headers)?;
    gate(&state, &user, &team_id, Role::Owner)?;
    let db = state.store();
    let team = db.team_by_id(&team_id)?.ok_or(ApiError::NotFound)?;
    let item = visible_environment(db, &id, &team)?;
    if !may_manage_environment(&user, &item.scope) {
        return Err(ApiError::Forbidden);
    }
    db.delete_environment(&id)?;
    activity::note(
        &state,
        &team_id,
        &user.username,
        "delete",
        "environment",
        &item.id,
        &item.name,
        "success",
    );
    Ok(no_content())
}
