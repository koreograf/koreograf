use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::backend::Backend;
use crate::db::{self, Credential, Project, Template, TemplateGroup, TemplateGroupDraft};
use crate::error::{ApiError, ApiJson, AppResult};
use crate::features::activity;
use crate::features::credentials;
use crate::features::identity::{team_role, AuthUser, Role};
use crate::features::inventories::{scan_project, ProjectContents};
use crate::features::jobs::{self, JobResponse, LaunchRequest};
use crate::http::{
    blank, empty_object, gate, no_content, require_description, require_name, team_header,
};
use crate::runner;
use crate::Shared;

use super::model::{
    LaunchBody, ProjectBody, ProjectListResponse, ProjectResponse, ProjectUpdateBody,
    SyncProjectResponse, SyncResponse,
};
use super::service::{
    check_team_ids, project_dir, template_group_position, validate_project_credential,
    validate_project_source, visible_project,
};

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/projects", get(list_projects).post(create_project))
        .route(
            "/projects/{id}",
            get(get_project).put(update_project).delete(delete_project),
        )
        .route("/projects/{id}/sync", post(sync_project))
        .route("/projects/{id}/contents", get(project_contents))
        .route("/templates", get(list_templates).post(create_template))
        .route(
            "/templates/{id}",
            get(get_template)
                .put(update_template)
                .delete(delete_template),
        )
        .route("/templates/{id}/launch", post(launch_template))
        .route(
            "/template-groups",
            get(list_template_groups)
                .post(create_template_group)
                .put(replace_template_groups),
        )
        .route(
            "/template-groups/{id}",
            get(get_template_group)
                .put(update_template_group)
                .delete(delete_template_group),
        )
}

pub async fn get_project(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<ProjectResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    if !db.project_visible(&id, &team)? {
        return Err(ApiError::NotFound);
    }
    let project = db.project(&id)?.ok_or(ApiError::NotFound)?;
    Ok(Json(ProjectResponse::new(&project, &team)))
}

pub async fn list_projects(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<Json<ProjectListResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    Ok(Json(ProjectListResponse(
        db.list_projects(&team)?
            .iter()
            .map(|project| ProjectResponse::new(project, &team))
            .collect(),
    )))
}

pub async fn update_project(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<ProjectUpdateBody>,
) -> AppResult<Json<ProjectResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let (updated, sync_changed, discard_checkout) =
        apply_project_update(&state, &user, &team, &id, body)?;
    activity::note(
        &state,
        &team,
        &user.username,
        "update",
        "project",
        &updated.id,
        &updated.name,
        "success",
    );
    let mut response = ProjectResponse::new(&updated, &team);
    if discard_checkout {
        jobs::discard_project_checkout(&state, &updated).await;
    }
    if sync_changed {
        let sync =
            SyncResponse::from_result(jobs::sync_project(&state, &updated, &user.username).await);
        let db = state.store();
        response = ProjectResponse::new(&db.project(&id)?.ok_or(ApiError::NotFound)?, &team);
        response.sync = Some(sync);
    }
    Ok(Json(response))
}

fn apply_project_update(
    state: &Shared,
    user: &AuthUser,
    team: &str,
    id: &str,
    body: ProjectUpdateBody,
) -> AppResult<(Project, bool, bool)> {
    let db = state.store();
    if !db.project_visible(id, team)? {
        return Err(ApiError::NotFound);
    }
    let project = db.project(id)?.ok_or(ApiError::NotFound)?;
    let name = match body.name {
        Some(name) => require_name(&name)?,
        None => project.name.clone(),
    };
    let source_type = body
        .source_type
        .unwrap_or_else(|| project.source_type.clone());
    let source = body.source.unwrap_or_else(|| project.source.clone());
    let revision = body.revision.unwrap_or_else(|| project.revision.clone());
    let (source, revision) =
        validate_project_source(state, user, &source_type, &source, &revision)?;
    let team_row = db.team_by_id(team)?.ok_or(ApiError::NotFound)?;
    let organization_id = resolve_organization_id(
        db,
        user,
        &team_row.organization_id,
        &project.organization_id,
        blank(body.organization_id),
    )?;
    let team_ids = body.team_ids.unwrap_or_else(|| project.team_ids.clone());
    check_team_ids(db, &organization_id, &team_ids)?;
    let source_changed = project.source_type != source_type || project.source != source;
    let owner = team == project.team_id;
    let credential_id = match body.credential_id {
        Some(raw) => {
            let requested = blank(Some(raw));
            if requested.is_none() && !owner && !source_changed {
                project.credential_id.clone()
            } else {
                validate_project_credential(db, team, requested.as_deref())?
            }
        }
        None if source_changed && !owner => None,
        None if source_changed => {
            validate_project_credential(db, team, project.credential_id.as_deref())?
        }
        None => project.credential_id.clone(),
    };
    db.set_project_details(id, &name, &source_type, &source, &revision)?;
    db.set_project_organization(id, &organization_id)?;
    db.replace_project_teams(id, &team_ids)?;
    db.set_project_credential(id, credential_id.as_deref())?;
    db.set_project_admin_saved(id, user.is_admin)?;
    let changed = project.source_type != source_type
        || project.source != source
        || project.revision != revision;
    let discard = changed && (project.source_type == "git" || source_type == "git");
    let updated = db.project(id)?.ok_or(ApiError::NotFound)?;
    Ok((updated, changed && source_type == "git", discard))
}

fn resolve_organization_id(
    db: &dyn Backend,
    user: &AuthUser,
    team_organization: &str,
    fallback: &str,
    requested: Option<String>,
) -> AppResult<String> {
    match requested {
        Some(organization_id) => {
            if !user.is_admin && organization_id != team_organization {
                return Err(ApiError::bad("a_project_stays_in_the_organization_of_the"));
            }
            db.organization(&organization_id)?
                .ok_or_else(|| ApiError::bad("organization_is_missing"))?;
            Ok(organization_id)
        }
        None => Ok(fallback.to_string()),
    }
}

pub async fn create_project(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<ProjectBody>,
) -> AppResult<(StatusCode, Json<ProjectResponse>)> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let name = require_name(&body.name)?;
    let (source, revision) = validate_project_source(
        &state,
        &user,
        &body.source_type,
        &body.source,
        &body.revision,
    )?;
    let db = state.store();
    let current = db.team_by_id(&team)?.ok_or(ApiError::NotFound)?;
    let organization_id = resolve_organization_id(
        db,
        &user,
        &current.organization_id,
        &current.organization_id,
        blank(body.organization_id),
    )?;
    check_team_ids(db, &organization_id, &body.team_ids)?;
    let credential_id =
        validate_project_credential(db, &team, blank(body.credential_id).as_deref())?;
    let project = Project {
        id: Uuid::new_v4().to_string(),
        team_id: team.clone(),
        organization_id,
        organization_name: String::new(),
        name,
        source_type: body.source_type,
        source,
        revision,
        credential_id,
        created_at: db::now(),
        team_ids: body.team_ids,
        last_sync_at: String::new(),
        last_sync_commit: String::new(),
        last_sync_status: String::new(),
        last_sync_by: String::new(),
        admin_saved: user.is_admin,
    };
    db.insert_project(&project)?;
    let stored = db.project(&project.id)?.ok_or(ApiError::NotFound)?;
    activity::note(
        &state,
        &team,
        &user.username,
        "create",
        "project",
        &stored.id,
        &stored.name,
        "success",
    );
    Ok((
        StatusCode::CREATED,
        Json(ProjectResponse::new(&stored, &team)),
    ))
}

pub async fn delete_project(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<axum::response::Response> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let name = {
        let db = state.store();
        db.project(&id)?
            .filter(|project| project.team_id == team)
            .map(|project| project.name)
            .unwrap_or_default()
    };
    state.store().delete_project(&id, &team)?;
    if !name.is_empty() {
        activity::note(
            &state,
            &team,
            &user.username,
            "delete",
            "project",
            &id,
            &name,
            "success",
        );
    }
    Ok(no_content())
}

pub async fn sync_project(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<SyncProjectResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let project = {
        let db = state.store();
        let project = db.project(&id)?.ok_or(ApiError::NotFound)?;
        if !db.project_visible(&id, &team)? {
            return Err(ApiError::NotFound);
        }
        project
    };
    let path = jobs::sync_project(&state, &project, &user.username).await?;
    Ok(Json(SyncProjectResponse { path }))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateBody {
    name: String,
    #[serde(default)]
    description: String,
    tool: String,
    project_id: Option<String>,
    inventory_id: Option<String>,
    credential_id: Option<String>,
    credential_ids: Option<Vec<String>>,
    environment_id: Option<String>,
    #[serde(default)]
    no_environment: bool,
    #[serde(default)]
    entrypoint: String,
    extra_vars: Option<Value>,
    spec: Option<Value>,
    #[serde(default = "default_true")]
    update_on_launch: bool,
    #[serde(default)]
    prompt_on_launch: bool,
    /// Fields the launch dialog may replace. An unknown name is rejected.
    #[serde(default)]
    prompt_fields: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_present")]
    group_id: Option<Option<String>>,
    #[serde(default)]
    fact_cache: bool,
    #[serde(default)]
    notify_recipients: Vec<String>,
    #[serde(default = "default_notify_events")]
    notify_events: String,
}

fn deserialize_present<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<String>::deserialize(deserializer)?))
}

fn default_true() -> bool {
    true
}

fn default_notify_events() -> String {
    "failed".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateGroupBody {
    name: String,
    #[serde(default)]
    position: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateGroupSaveBody {
    groups: Vec<TemplateGroupSaveItem>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateGroupSaveItem {
    #[serde(default)]
    id: Option<String>,
    name: String,
}

#[derive(Serialize)]
pub(super) struct TemplateGroupResponse {
    id: String,
    team_id: String,
    name: String,
    position: i64,
}

impl TemplateGroupResponse {
    fn new(group: &TemplateGroup) -> Self {
        Self {
            id: group.id.clone(),
            team_id: group.team_id.clone(),
            name: group.name.clone(),
            position: group.position,
        }
    }
}

#[derive(Serialize)]
#[serde(transparent)]
pub(super) struct TemplateGroupListResponse(Vec<TemplateGroupResponse>);
#[derive(Serialize)]
pub(super) struct TemplateResponse {
    id: String,
    team_id: String,
    name: String,
    description: String,
    tool: String,
    project_id: Option<String>,
    inventory_id: Option<String>,
    credential_id: Option<String>,
    credential_ids: Vec<String>,
    environment_id: Option<String>,
    no_environment: bool,
    entrypoint: String,
    extra_vars: Value,
    spec: Value,
    created_at: String,
    update_on_launch: bool,
    prompt_on_launch: bool,
    prompt_fields: Vec<String>,
    group_id: Option<String>,
    fact_cache: bool,
    notify_recipients: Vec<String>,
    notify_events: String,
}

impl TemplateResponse {
    fn new(template: &Template, credential_ids: &[String]) -> Self {
        let credential_ids = if credential_ids.is_empty() {
            template
                .credential_id
                .clone()
                .into_iter()
                .collect::<Vec<_>>()
        } else {
            credential_ids.to_vec()
        };
        Self {
            id: template.id.clone(),
            team_id: template.team_id.clone(),
            name: template.name.clone(),
            description: template.description.clone(),
            tool: template.tool.clone(),
            project_id: template.project_id.clone(),
            inventory_id: template.inventory_id.clone(),
            credential_id: template.credential_id.clone(),
            credential_ids,
            environment_id: template.environment_id.clone(),
            no_environment: template.no_environment,
            entrypoint: template.entrypoint.clone(),
            extra_vars: db::json_object(&template.extra_vars),
            spec: db::json_object(&template.spec),
            created_at: template.created_at.clone(),
            update_on_launch: template.update_on_launch,
            prompt_on_launch: template.prompt_on_launch,
            prompt_fields: template.prompt_fields(),
            group_id: template.group_id.clone(),
            fact_cache: template.fact_cache,
            notify_recipients: serde_json::from_str(&template.notify_recipients)
                .unwrap_or_default(),
            notify_events: template.notify_events.clone(),
        }
    }

    fn redacting_extra_vars(mut self, redact: bool) -> Self {
        if redact {
            self.extra_vars = crate::redact::redact_extra_vars(&self.extra_vars);
        }
        self
    }
}

#[derive(Serialize)]
#[serde(transparent)]
pub(super) struct TemplateListResponse(Vec<TemplateResponse>);

pub async fn list_templates(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<Json<TemplateListResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    let redact = team_role(db, &user, &team, Role::Viewer)? == Role::Viewer;
    let items = db.list_templates(&team)?;
    let links = db.list_template_credential_links(&team)?;
    let mut by_template: HashMap<String, Vec<String>> = HashMap::new();
    for (template_id, credential_id) in links {
        by_template
            .entry(template_id)
            .or_default()
            .push(credential_id);
    }
    Ok(Json(TemplateListResponse(
        items
            .iter()
            .map(|item| {
                let ids = by_template.get(&item.id).map(Vec::as_slice).unwrap_or(&[]);
                TemplateResponse::new(item, ids).redacting_extra_vars(redact)
            })
            .collect(),
    )))
}

pub async fn get_template(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<TemplateResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    let redact = team_role(db, &user, &team, Role::Viewer)? == Role::Viewer;
    let template = db
        .template(&id)?
        .filter(|template| template.team_id == team)
        .ok_or(ApiError::NotFound)?;
    let credential_ids = db.template_credential_ids(&template.id)?;
    Ok(Json(
        TemplateResponse::new(&template, &credential_ids).redacting_extra_vars(redact),
    ))
}

pub async fn create_template(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<TemplateBody>,
) -> AppResult<(StatusCode, Json<TemplateResponse>)> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let (mut template, credential_ids) = build_template(&state, &team, None, body)?;
    template.admin_saved = user.is_admin;
    let db = state.store();
    db.insert_template(&template, &credential_ids)?;
    activity::note(
        &state,
        &template.team_id,
        &user.username,
        "create",
        "template",
        &template.id,
        &template.name,
        "success",
    );
    Ok((
        StatusCode::CREATED,
        Json(TemplateResponse::new(&template, &credential_ids)),
    ))
}

pub async fn update_template(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<TemplateBody>,
) -> AppResult<Json<TemplateResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let (mut template, credential_ids) = build_template(&state, &team, Some(id), body)?;
    template.admin_saved = user.is_admin;
    let db = state.store();
    db.update_template(&template, &credential_ids)?;
    activity::note(
        &state,
        &template.team_id,
        &user.username,
        "update",
        "template",
        &template.id,
        &template.name,
        "success",
    );
    Ok(Json(TemplateResponse::new(&template, &credential_ids)))
}

pub async fn delete_template(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Response> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let db = state.store();
    let name = db
        .template(&id)?
        .filter(|template| template.team_id == team)
        .map(|template| template.name)
        .unwrap_or_default();
    let mut names = db.workflows_using_template(&id, &team)?;
    names.extend(db.hooks_using_template(&id, &team)?);
    if !names.is_empty() {
        return Err(ApiError::conflict_vars(
            "template_is_in_use",
            [("names", names.join(", "))],
        ));
    }
    db.delete_template(&id, &team)?;
    if !name.is_empty() {
        activity::note(
            &state,
            &team,
            &user.username,
            "delete",
            "template",
            &id,
            &name,
            "success",
        );
    }
    Ok(no_content())
}

pub async fn launch_template(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<LaunchBody>,
) -> AppResult<(StatusCode, Json<JobResponse>)> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let trigger = body.trigger()?;
    let extra = body.extra_vars;
    if !extra.is_object() {
        return Err(ApiError::bad("extra_vars_must_be_an_object"));
    }
    let job_id = jobs::launch(
        &state,
        LaunchRequest {
            team_id: team,
            template_id: id,
            extra_vars: extra,
            launched_by: user.username,
            trigger,
            workflow_job_id: None,
            workflow_node_id: None,
            parameters_override: None,
            overrides: jobs::LaunchOverrides {
                inventory_id: body.inventory_id,
                credential_ids: body.credential_ids,
                spec: body.spec,
                launch_with_options: body.launch_with_options,
                extra_vars_are_overrides: true,
            },
        },
    )?;
    let db = state.store();
    let job = db.job(&job_id)?.ok_or(ApiError::NotFound)?;
    Ok((StatusCode::ACCEPTED, Json(JobResponse::new(&job, None))))
}
pub async fn list_template_groups(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<Json<TemplateGroupListResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    Ok(Json(TemplateGroupListResponse(
        db.list_template_groups(&team)?
            .iter()
            .map(TemplateGroupResponse::new)
            .collect(),
    )))
}

pub async fn get_template_group(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<TemplateGroupResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let db = state.store();
    let group = db
        .template_group(&id)?
        .filter(|group| group.team_id == team)
        .ok_or(ApiError::NotFound)?;
    Ok(Json(TemplateGroupResponse::new(&group)))
}

pub async fn create_template_group(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<TemplateGroupBody>,
) -> AppResult<(StatusCode, Json<TemplateGroupResponse>)> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let group = TemplateGroup {
        id: Uuid::new_v4().to_string(),
        team_id: team,
        name: require_name(&body.name)?,
        position: i64::from(template_group_position(body.position.unwrap_or(0))?),
    };
    let db = state.store();
    db.insert_template_group(&group)?;
    Ok((
        StatusCode::CREATED,
        Json(TemplateGroupResponse::new(&group)),
    ))
}

pub async fn update_template_group(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<TemplateGroupBody>,
) -> AppResult<Json<TemplateGroupResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let db = state.store();
    let existing = db
        .template_group(&id)?
        .filter(|group| group.team_id == team)
        .ok_or(ApiError::NotFound)?;
    let group = TemplateGroup {
        id: existing.id,
        team_id: team,
        name: require_name(&body.name)?,
        position: i64::from(template_group_position(
            body.position.unwrap_or(existing.position.max(0)),
        )?),
    };
    db.update_template_group(&group)?;
    Ok(Json(TemplateGroupResponse::new(&group)))
}

pub async fn delete_template_group(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Response> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let db = state.store();
    db.delete_template_group(&id, &team)?;
    Ok(no_content())
}

pub async fn replace_template_groups(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<TemplateGroupSaveBody>,
) -> AppResult<Json<TemplateGroupListResponse>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Operator)?;
    let items: Vec<TemplateGroupDraft> = body
        .groups
        .into_iter()
        .map(|item| TemplateGroupDraft {
            id: item.id,
            name: item.name,
        })
        .collect();
    let db = state.store();
    Ok(Json(TemplateGroupListResponse(
        db.replace_template_groups(&team, &items)?
            .iter()
            .map(TemplateGroupResponse::new)
            .collect(),
    )))
}

fn build_template(
    state: &Shared,
    team: &str,
    id: Option<String>,
    body: TemplateBody,
) -> AppResult<(Template, Vec<String>)> {
    let requested_ids = requested_credential_ids(&body);
    let (extra, spec, entrypoint) = template_content(&body)?;
    let project_id = blank(body.project_id.clone());
    let inventory_id = blank(body.inventory_id.clone());
    let environment_id = blank(body.environment_id.clone());
    let no_environment = environment_id.is_none() && body.no_environment;
    let refs = TemplateRefs {
        project_id: project_id.as_deref(),
        inventory_id: inventory_id.as_deref(),
        environment_id: environment_id.as_deref(),
    };
    let dependencies =
        load_template_dependencies(state, team, &body, &refs, id.as_deref(), &requested_ids)?;
    let TemplateDependencies {
        created_at,
        loaded,
        previous_ids,
        group_id,
    } = dependencies;
    let chosen = credentials::assign_loaded(state, team, &loaded)?;
    for credential in &loaded {
        if !credentials::kind_fits_tool(&body.tool, &credential.kind)
            && !previous_ids.iter().any(|id| id == &credential.id)
        {
            return Err(ApiError::bad("this_credential_kind_does_not_fit_the_tool"));
        }
    }
    let credential_ids = chosen.ids;
    let credential_id = chosen.primary_id;
    let prompt_fields = checked_prompt_fields(&body)?;
    let (notify_recipients, notify_events) = checked_notifications(&body)?;
    Ok((
        Template {
            id: id.unwrap_or_else(|| Uuid::new_v4().to_string()),
            team_id: team.to_string(),
            name: require_name(&body.name)?,
            description: require_description(&body.description)?,
            tool: body.tool,
            project_id,
            inventory_id,
            credential_id,
            environment_id,
            no_environment,
            entrypoint,
            extra_vars: extra.to_string(),
            spec: spec.to_string(),
            created_at,
            update_on_launch: body.update_on_launch,
            admin_saved: false,
            prompt_on_launch: body.prompt_on_launch,
            prompt_fields: serde_json::to_string(&prompt_fields)
                .unwrap_or_else(|_| "[]".to_string()),
            group_id,
            fact_cache: body.fact_cache,
            notify_recipients: serde_json::to_string(&notify_recipients)
                .unwrap_or_else(|_| "[]".into()),
            notify_events,
        },
        credential_ids,
    ))
}

struct TemplateRefs<'a> {
    project_id: Option<&'a str>,
    inventory_id: Option<&'a str>,
    environment_id: Option<&'a str>,
}

struct TemplateDependencies {
    created_at: String,
    loaded: Vec<Credential>,
    previous_ids: Vec<String>,
    group_id: Option<String>,
}

fn template_content(body: &TemplateBody) -> AppResult<(Value, Value, String)> {
    if !runner::known_tool(&body.tool) {
        return Err(ApiError::bad("tool_is_ansible_opentofu_or_shell"));
    }
    runner::check_relative(body.entrypoint.trim()).map_err(ApiError::from)?;
    let extra = body.extra_vars.clone().unwrap_or_else(empty_object);
    let spec = body.spec.clone().unwrap_or_else(empty_object);
    if !extra.is_object() || !spec.is_object() {
        return Err(ApiError::bad("template.vars_not_objects"));
    }
    if body.tool == "ansible" {
        runner::check_ansible_spec(&spec).map_err(ApiError::from)?;
    }
    if let Some(action) = spec.get("action").and_then(Value::as_str) {
        if !matches!(action, "plan" | "apply") {
            return Err(ApiError::bad("action_is_plan_or_apply"));
        }
    }
    let entrypoint = body.entrypoint.trim().to_string();
    let inline = spec.get("script").and_then(Value::as_str).unwrap_or("");
    if body.tool == "ansible" && entrypoint.is_empty() {
        return Err(ApiError::bad("ansible_needs_a_playbook_as_the_entry"));
    }
    if body.tool == "opentofu" && entrypoint.is_empty() {
        return Err(ApiError::bad("opentofu_needs_a_module_directory"));
    }
    if body.tool == "shell" && entrypoint.is_empty() && inline.is_empty() {
        return Err(ApiError::bad("shell_needs_a_path_or_spec_script"));
    }
    Ok((extra, spec, entrypoint))
}

fn load_template_dependencies(
    state: &Shared,
    team: &str,
    body: &TemplateBody,
    refs: &TemplateRefs<'_>,
    id: Option<&str>,
    requested_ids: &[String],
) -> AppResult<TemplateDependencies> {
    let db = state.store();
    if let Some(project_id) = refs.project_id {
        db.project(project_id)?
            .ok_or_else(|| ApiError::bad("project_is_missing"))?;
        if !db.project_visible(project_id, team)? {
            return Err(ApiError::bad("this_project_is_not_visible_to_this_team"));
        }
    }
    if let Some(inventory_id) = refs.inventory_id {
        let inventory = db.inventory(inventory_id)?.ok_or(ApiError::NotFound)?;
        if inventory.team_id != team {
            return Err(ApiError::NotFound);
        }
    }
    check_template_environment(db, team, &body.tool, refs.environment_id)?;
    let current = match id {
        Some(id) => db.template(id)?,
        None => None,
    };
    let created_at = current
        .as_ref()
        .map(|item| item.created_at.clone())
        .unwrap_or_else(db::now);
    let mut loaded = Vec::with_capacity(requested_ids.len());
    for credential_id in requested_ids {
        let credential = db.credential(credential_id)?.ok_or(ApiError::NotFound)?;
        loaded.push(credential);
    }
    let previous_ids = match id {
        Some(id) => db.template_credential_ids(id)?,
        None => Vec::new(),
    };
    let group_id = match &body.group_id {
        Some(value) => match value.as_deref().map(str::trim) {
            Some("") | None => None,
            Some(raw) => {
                let group = db
                    .template_group(raw)?
                    .filter(|group| group.team_id == team)
                    .ok_or_else(|| ApiError::bad("template_group_is_missing"))?;
                Some(group.id)
            }
        },
        None => current.and_then(|item| item.group_id),
    };
    Ok(TemplateDependencies {
        created_at,
        loaded,
        previous_ids,
        group_id,
    })
}

fn check_template_environment(
    db: &dyn Backend,
    team: &str,
    tool: &str,
    environment_id: Option<&str>,
) -> AppResult<()> {
    let Some(environment_id) = environment_id else {
        return Ok(());
    };
    let environment = db
        .environment(environment_id)?
        .ok_or_else(|| ApiError::bad("execution_environment_is_missing"))?;
    let owner = db.team_by_id(team)?.ok_or(ApiError::NotFound)?;
    if !db::environment_visible(&environment, &owner) {
        return Err(ApiError::bad(
            "the_execution_environment_is_not_visible_to_this",
        ));
    }
    if !runner::environment_fits_tool(tool, &environment.tool) {
        return Err(ApiError::bad(
            "the_execution_environment_is_for_another_tool",
        ));
    }
    Ok(())
}

fn checked_prompt_fields(body: &TemplateBody) -> AppResult<Vec<String>> {
    for field in &body.prompt_fields {
        if !db::PROMPT_FIELDS.contains(&field.as_str()) {
            return Err(ApiError::bad_vars(
                "unknown_prompt_field",
                [("field", field.as_str())],
            ));
        }
    }
    Ok(db::normalize_prompt_fields(&body.tool, &body.prompt_fields))
}

fn checked_notifications(body: &TemplateBody) -> AppResult<(Vec<String>, String)> {
    Ok((
        crate::features::mail::validate_recipients(&body.notify_recipients)?,
        crate::features::mail::validate_notify_events(&body.notify_events)?,
    ))
}

fn requested_credential_ids(body: &TemplateBody) -> Vec<String> {
    if let Some(ids) = &body.credential_ids {
        return ids.iter().map(|id| id.trim().to_string()).collect();
    }
    blank(body.credential_id.clone()).into_iter().collect()
}

pub async fn project_contents(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<ProjectContents>> {
    let team = team_header(&headers)?;
    gate(&state, &user, &team, Role::Viewer)?;
    let project = visible_project(&state, &id, &team)?;
    let root = project_dir(&state, &project)?;
    let contents = scan_project(&root).map_err(ApiError::bad)?;
    Ok(Json(contents))
}
