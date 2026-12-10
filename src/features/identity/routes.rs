use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::backend::Backend;
use crate::crypto::{self, hash_password};
use crate::db::{self, Organization};
use crate::error::{ApiError, ApiJson, AppResult};
use crate::http::{blank, gate, no_content, require_description, require_name};
use crate::Shared;

use super::model::{
    AccountDetailResponse, AccountListResponse, AccountResponse, AuthUser, ClientPeer,
    CreatedTokenResponse, LoginBody, MeUpdate, ProfileResponse, Role, SessionListResponse,
    SessionPageResponse, SessionResponse, TokenBody, TokenListResponse, TokenResponse, UserBody,
    UserUpdate,
};
use super::service::{
    authenticate, clear_cookie, client_source, directory_unreachable, disabled_sign_in,
    forget_setup_password, ldap_failure_hint, local_password_ok, new_password, new_username,
    normalize, prepare_token, profile_email, profile_json, provision_ldap, read_cookie,
    rehash_password, request_cookie_secure, require_admin, session_response, signin_failed,
    signin_remaining, signin_succeeded, throttled, trimmed_display, PASSWORD_MIN_CHARS,
};

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/me", get(me).put(update_me))
        .route("/me/sessions", get(list_sessions).delete(end_sessions))
        .route("/me/sessions/{id}", delete(revoke_session))
        .route("/me/tokens", get(list_tokens).post(create_token))
        .route("/me/tokens/{id}", delete(delete_token))
        .route("/users", get(list_users).post(create_user))
        .route(
            "/users/{id}",
            get(get_user).put(update_user).delete(delete_user),
        )
        .route("/teams", get(list_teams).post(create_team))
        .route("/teams/{id}", put(update_team))
        .route("/teams/{id}/members", get(list_members).post(add_member))
        .route("/teams/{id}/members/{user_id}", delete(remove_member))
        .route(
            "/organizations",
            get(list_organizations).post(create_organization),
        )
        .route(
            "/organizations/{id}",
            get(get_organization).put(update_organization),
        )
}

pub async fn login(
    State(state): State<Shared>,
    headers: HeaderMap,
    peer: ClientPeer,
    ApiJson(body): ApiJson<LoginBody>,
) -> Result<Response, ApiError> {
    let username = normalize(&body.username)?;
    let source = client_source(&state.cfg, &headers, peer.0);
    if let Some(retry) = signin_remaining(&state.cfg.data_dir, &username, &source) {
        tracing::warn!(
            username = %username,
            client_ip = %source,
            retry_after = retry.as_secs().max(1),
            "sign-in refused after repeated failures"
        );
        return Ok(throttled(retry));
    }
    if body.password.is_empty() {
        return sign_in_failed(&state, &username, &source, None);
    }
    let local = state.store().user_by_username(&username)?;
    if local
        .as_ref()
        .is_some_and(|user| user.auth_source == "service")
    {
        return sign_in_failed(&state, &username, &source, Some("service_account"));
    }
    if local_password_ok(local.as_ref(), &body.password) {
        if let Some(user) = local {
            rehash_password(&state, &user, &body.password)?;
            return start_session(&state, &headers, user, &username, &source);
        }
    }
    let directory = crate::features::operations::load(&state)?
        .directory()
        .cloned();
    if let Some(cfg) = directory {
        return directory_sign_in(&state, &headers, cfg, &username, &body.password, &source).await;
    }
    sign_in_failed(&state, &username, &source, None)
}

fn sign_in_failed(
    state: &Shared,
    username: &str,
    source: &str,
    reason: Option<&str>,
) -> Result<Response, ApiError> {
    signin_failed(&state.cfg.data_dir, username, source);
    match reason {
        Some(reason) => tracing::warn!(
            username = %username,
            client_ip = %source,
            reason,
            "sign-in failed"
        ),
        None => tracing::warn!(
            username = %username,
            client_ip = %source,
            "sign-in failed"
        ),
    }
    Err(ApiError::SignInFailed)
}

fn start_session(
    state: &Shared,
    headers: &HeaderMap,
    user: db::User,
    username: &str,
    source: &str,
) -> Result<Response, ApiError> {
    if user.disabled {
        return Err(disabled_sign_in(state, username, source));
    }
    signin_succeeded(&state.cfg.data_dir, username, source);
    forget_setup_password(state, &user);
    session_response(state, headers, &user, source)
}

async fn directory_sign_in(
    state: &Shared,
    headers: &HeaderMap,
    cfg: crate::config::LdapConfig,
    username: &str,
    password: &str,
    source: &str,
) -> Result<Response, ApiError> {
    match authenticate(&cfg, username, password).await {
        Ok(identity) => {
            let user = provision_ldap(state, identity)?;
            start_session(state, headers, user, username, source)
        }
        Err(err) => {
            tracing::warn!(
                username = %username,
                client_ip = %source,
                error = %err,
                hint = ldap_failure_hint(&err),
                "LDAP sign-in failed"
            );
            if err == "the_ldap_filter_is_invalid" {
                return Err(ApiError::unavailable("the_ldap_filter_is_invalid"));
            }
            if directory_unreachable(&err) {
                return Err(ApiError::DirectoryUnavailable);
            }
            signin_failed(&state.cfg.data_dir, username, source);
            Err(ApiError::SignInFailed)
        }
    }
}

pub async fn logout(
    State(state): State<Shared>,
    headers: axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    if let Some(token) = read_cookie(&headers, "koreograf_session") {
        state.store().delete_session(&token)?;
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&clear_cookie(request_cookie_secure(&state.cfg, &headers)))
            .map_err(|err| ApiError::Internal(err.to_string()))?,
    );
    Ok(response)
}

fn current_session_id(state: &Shared, headers: &HeaderMap) -> AppResult<Option<String>> {
    match read_cookie(headers, "koreograf_session") {
        Some(token) => state.store().session_id(&token),
        None => Ok(None),
    }
}

fn end_other_sessions(state: &Shared, headers: &HeaderMap, user_id: &str) -> AppResult<()> {
    match current_session_id(state, headers)? {
        Some(id) => state.store().delete_other_user_sessions(user_id, &id),
        None => state.store().delete_user_sessions(user_id),
    }
}

const SESSION_PAGE_SIZE: i64 = 10;
const SESSION_PAGE_SIZE_MAX: i64 = 100;

#[derive(Deserialize)]
pub struct SessionListQuery {
    limit: Option<String>,
    offset: Option<String>,
}

fn session_page_number(value: Option<String>, field: &str) -> AppResult<Option<i64>> {
    match value.map(|item| item.trim().to_string()) {
        Some(item) if !item.is_empty() => item
            .parse::<i64>()
            .map(Some)
            .map_err(|_| ApiError::bad_vars("invalid_query_parameter", [("field", field)])),
        _ => Ok(None),
    }
}

pub async fn list_sessions(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Query(query): Query<SessionListQuery>,
) -> AppResult<Json<SessionListResponse>> {
    let current = current_session_id(&state, &headers)?;
    let sessions = state
        .store()
        .list_sessions(&user.id)?
        .iter()
        .map(|session| {
            SessionResponse::new(session, current.as_deref() == Some(session.id.as_str()))
        })
        .collect::<Vec<_>>();
    let limit = session_page_number(query.limit, "limit")?;
    let offset = session_page_number(query.offset, "offset")?;
    if limit.is_none() && offset.is_none() {
        return Ok(Json(SessionListResponse::All(sessions)));
    }
    let page_size = limit
        .unwrap_or(SESSION_PAGE_SIZE)
        .clamp(1, SESSION_PAGE_SIZE_MAX);
    let offset = offset.unwrap_or(0).max(0);
    let total = sessions.len();
    let page_size = usize::try_from(page_size).unwrap_or(usize::MAX);
    let offset = usize::try_from(offset).unwrap_or(usize::MAX);
    let sessions = sessions.into_iter().skip(offset).take(page_size).collect();
    Ok(Json(SessionListResponse::Page(SessionPageResponse {
        sessions,
        total,
    })))
}

pub async fn end_sessions(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
) -> AppResult<Response> {
    end_other_sessions(&state, &headers, &user.id)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn revoke_session(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Response> {
    let current = current_session_id(&state, &headers)?;
    if !state.store().revoke_session(&id, &user.id)? {
        return Err(ApiError::NotFound);
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    if current.as_deref() == Some(id.as_str()) {
        response.headers_mut().insert(
            header::SET_COOKIE,
            HeaderValue::from_str(&clear_cookie(request_cookie_secure(&state.cfg, &headers)))
                .map_err(|err| ApiError::Internal(err.to_string()))?,
        );
    }
    Ok(response)
}

pub async fn me(
    State(state): State<Shared>,
    user: AuthUser,
) -> Result<Json<ProfileResponse>, ApiError> {
    Ok(Json(profile_json(&state, &user)?))
}

pub async fn update_me(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<MeUpdate>,
) -> AppResult<Json<ProfileResponse>> {
    let display = trimmed_display(&body.display_name)?;
    let existing = state
        .store()
        .user_by_id(&user.id)?
        .ok_or(ApiError::NotFound)?;
    if existing.auth_source != "local" && !body.password.is_empty() {
        return Err(ApiError::bad(
            "the_password_comes_from_ldap_or_active_directory",
        ));
    }
    if existing.auth_source == "local"
        && !body.password.is_empty()
        && !local_password_ok(Some(&existing), &body.current_password)
    {
        return Err(ApiError::bad("current_password_is_wrong"));
    }
    let email = profile_email(
        &existing.auth_source,
        existing.email.as_deref(),
        body.email.as_deref(),
    )?;
    let password_hash = new_password(&existing, &body.password)?;
    state.store().update_profile(
        &user.id,
        display,
        email.as_deref(),
        password_hash.as_deref(),
    )?;
    if password_hash.is_some() {
        end_other_sessions(&state, &headers, &user.id)?;
        forget_setup_password(&state, &existing);
    }
    let updated = state
        .store()
        .user_by_id(&user.id)?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(profile_json(&state, &updated.into())?))
}

/// A service account manages its tokens through `/api/v1/service-accounts`,
/// not through the personal-token routes.
fn reject_service_account(user: &AuthUser) -> AppResult<()> {
    if user.auth_source == "service" {
        Err(ApiError::Forbidden)
    } else {
        Ok(())
    }
}

pub async fn list_tokens(
    State(state): State<Shared>,
    user: AuthUser,
) -> AppResult<Json<TokenListResponse>> {
    reject_service_account(&user)?;
    let tokens = state.store().list_api_tokens(&user.id)?;
    Ok(Json(TokenListResponse(
        tokens.iter().map(TokenResponse::new).collect(),
    )))
}

pub async fn create_token(
    State(state): State<Shared>,
    user: AuthUser,
    ApiJson(body): ApiJson<TokenBody>,
) -> Result<(StatusCode, Json<CreatedTokenResponse>), ApiError> {
    reject_service_account(&user)?;
    let token = prepare_token(&body)?;
    let times = db::ApiTokenTimes {
        created_at: token.created_at.clone(),
        expires_at: token.expires_at.clone(),
        scope: token.scope.clone(),
    };
    state.store().create_api_token(
        &token.id,
        &user.id,
        &token.name,
        &token.prefix,
        &crypto::hash_api_token(&token.secret),
        &times,
    )?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedTokenResponse {
            id: token.id,
            name: token.name,
            prefix: token.prefix,
            scope: token.scope,
            secret: token.secret,
            created_at: token.created_at,
            last_used_at: None,
            expires_at: token.expires_at,
        }),
    ))
}

pub async fn delete_token(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Response> {
    reject_service_account(&user)?;
    if !state.store().delete_api_token(&id, &user.id)? {
        return Err(ApiError::NotFound);
    }
    Ok(no_content())
}

pub async fn list_users(
    State(state): State<Shared>,
    user: AuthUser,
) -> AppResult<Json<AccountListResponse>> {
    require_admin(&user)?;
    let users = state.store().list_users()?;
    Ok(Json(AccountListResponse(
        users
            .iter()
            .map(|(item, team_count)| AccountResponse::new(item, *team_count))
            .collect(),
    )))
}

pub async fn get_user(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<AccountDetailResponse>> {
    require_admin(&user)?;
    let found = state.store().user_by_id(&id)?.ok_or(ApiError::NotFound)?;
    let memberships = state.store().list_user_memberships(&id)?;
    Ok(Json(AccountDetailResponse::new(&found, &memberships)))
}

pub async fn create_user(
    State(state): State<Shared>,
    user: AuthUser,
    ApiJson(body): ApiJson<UserBody>,
) -> Result<(StatusCode, Json<AccountResponse>), ApiError> {
    require_admin(&user)?;
    if body.password.chars().count() < PASSWORD_MIN_CHARS {
        return Err(ApiError::bad("password_needs_at_least_8_characters"));
    }
    let display = trimmed_display(&body.display_name)?;
    let username = new_username(state.store(), &body.username)?;
    state.store().insert_user(
        &Uuid::new_v4().to_string(),
        &username,
        display,
        Some(&hash_password(&body.password)),
        "local",
        body.is_admin,
    )?;
    let created = state
        .store()
        .user_by_username(&username)?
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::CREATED, Json(AccountResponse::new(&created, 0))))
}

pub async fn update_user(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UserUpdate>,
) -> AppResult<Json<AccountDetailResponse>> {
    require_admin(&user)?;
    let display = trimmed_display(&body.display_name)?;
    let existing = state.store().user_by_id(&id)?.ok_or(ApiError::NotFound)?;
    if existing.auth_source == "service" {
        if body.is_admin {
            return Err(ApiError::bad("a_service_account_is_never_an_administrator"));
        }
        if !body.password.is_empty() {
            return Err(ApiError::bad("a_service_account_has_no_password"));
        }
    }
    if body.disabled && id == user.id {
        return Err(ApiError::bad("you_cannot_disable_your_own_account"));
    }
    let password_hash = new_password(&existing, &body.password)?;
    let removes_active_admin =
        existing.is_admin && !existing.disabled && !(body.is_admin && !body.disabled);
    if removes_active_admin {
        if !state.store().update_user_guarded(
            &id,
            display,
            body.is_admin,
            body.disabled,
            password_hash.as_deref(),
        )? {
            return Err(ApiError::bad("the_last_administrator_stays"));
        }
    } else {
        state.store().update_user(
            &id,
            display,
            body.is_admin,
            body.disabled,
            password_hash.as_deref(),
        )?;
    }
    if password_hash.is_some() || (body.disabled && !existing.disabled) {
        if id == user.id {
            end_other_sessions(&state, &headers, &id)?;
        } else {
            state.store().delete_user_sessions(&id)?;
        }
    }
    if password_hash.is_some() {
        forget_setup_password(&state, &existing);
    }
    let updated = state.store().user_by_id(&id)?.ok_or(ApiError::NotFound)?;
    let memberships = state.store().list_user_memberships(&id)?;
    Ok(Json(AccountDetailResponse::new(&updated, &memberships)))
}

pub async fn delete_user(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Response> {
    require_admin(&user)?;
    if id == user.id {
        return Err(ApiError::bad("you_cannot_delete_your_own_account"));
    }
    let existing = state.store().user_by_id(&id)?.ok_or(ApiError::NotFound)?;
    let removes_active_admin = existing.is_admin && !existing.disabled;
    if removes_active_admin {
        if !state.store().delete_user_guarded(&id)? {
            return Err(ApiError::bad("the_last_administrator_stays"));
        }
    } else if !state.store().delete_user(&id)? {
        return Err(ApiError::NotFound);
    }
    Ok(no_content())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamBody {
    name: String,
    #[serde(default)]
    description: String,
    ldap_group: Option<String>,
    organization_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberBody {
    username: String,
    role: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrganizationBody {
    name: String,
    #[serde(default)]
    description: String,
}
#[derive(Serialize)]
pub(super) struct TeamResponse {
    id: String,
    name: String,
    description: String,
    ldap_group: Option<String>,
    organization_id: String,
    organization_name: String,
    created_at: String,
}

impl TeamResponse {
    fn new(team: &db::Team) -> Self {
        Self {
            id: team.id.clone(),
            name: team.name.clone(),
            description: team.description.clone(),
            ldap_group: team.ldap_group.clone(),
            organization_id: team.organization_id.clone(),
            organization_name: team.organization_name.clone(),
            created_at: team.created_at.clone(),
        }
    }
}

#[derive(Serialize)]
pub(super) struct TeamRoleResponse {
    #[serde(flatten)]
    team: TeamResponse,
    role: String,
}

#[derive(Serialize)]
#[serde(transparent)]
pub(super) struct TeamListResponse(Vec<TeamRoleResponse>);

#[derive(Serialize)]
#[serde(transparent)]
pub(super) struct MemberListResponse(Vec<db::Member>);

#[derive(Serialize)]
pub(super) struct MemberCreatedResponse {
    user_id: String,
    role: String,
}

pub async fn list_teams(
    State(state): State<Shared>,
    user: AuthUser,
) -> AppResult<Json<TeamListResponse>> {
    let teams = state.store().list_teams_for_user(&user.id, user.is_admin)?;
    Ok(Json(TeamListResponse(
        teams
            .into_iter()
            .map(|(team, role)| TeamRoleResponse {
                team: TeamResponse::new(&team),
                role,
            })
            .collect(),
    )))
}

pub async fn create_team(
    State(state): State<Shared>,
    user: AuthUser,
    ApiJson(body): ApiJson<TeamBody>,
) -> AppResult<(StatusCode, Json<TeamResponse>)> {
    if !user.is_admin {
        return Err(ApiError::Forbidden);
    }
    let name = require_name(&body.name)?;
    let id = Uuid::new_v4().to_string();
    let ldap_group = blank(body.ldap_group);
    let organization_id = organization_for_new_team(state.store(), body.organization_id, &name)?;
    state.store().insert_team(
        &id,
        &organization_id,
        &name,
        &require_description(&body.description)?,
        ldap_group.as_deref(),
    )?;
    state
        .store()
        .upsert_membership(&id, &user.id, "owner", "manual")?;
    let team = state.store().team_by_id(&id)?.ok_or(ApiError::NotFound)?;
    Ok((StatusCode::CREATED, Json(TeamResponse::new(&team))))
}

pub async fn update_team(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<TeamBody>,
) -> AppResult<Json<TeamResponse>> {
    gate(&state, &user, &id, Role::Owner)?;
    let name = require_name(&body.name)?;
    let ldap_group = blank(body.ldap_group);
    if let Some(organization_id) = blank(body.organization_id) {
        if !user.is_admin {
            return Err(ApiError::Forbidden);
        }
        state
            .store()
            .organization(&organization_id)?
            .ok_or_else(|| ApiError::bad("organization_is_missing"))?;
        state.store().set_team_organization(&id, &organization_id)?;
    }
    state.store().update_team(
        &id,
        &name,
        &require_description(&body.description)?,
        ldap_group.as_deref(),
    )?;
    let team = state.store().team_by_id(&id)?.ok_or(ApiError::NotFound)?;
    Ok(Json(TeamResponse::new(&team)))
}

fn organization_for_new_team(
    store: &dyn Backend,
    requested: Option<String>,
    team_name: &str,
) -> AppResult<String> {
    if let Some(organization_id) = blank(requested) {
        store
            .organization(&organization_id)?
            .ok_or_else(|| ApiError::bad("organization_is_missing"))?;
        return Ok(organization_id);
    }
    if let Some(existing) = store.organization_by_name(team_name)? {
        return Ok(existing.id);
    }
    let organization_id = Uuid::new_v4().to_string();
    store.insert_organization(&organization_id, team_name, "")?;
    Ok(organization_id)
}

pub async fn list_members(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<MemberListResponse>> {
    gate(&state, &user, &id, Role::Viewer)?;
    let members = state.store().list_members(&id)?;
    Ok(Json(MemberListResponse(members)))
}

pub async fn add_member(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<MemberBody>,
) -> AppResult<(StatusCode, Json<MemberCreatedResponse>)> {
    gate(&state, &user, &id, Role::Owner)?;
    let role =
        Role::parse(&body.role).ok_or_else(|| ApiError::bad("role_is_viewer_operator_or_owner"))?;
    let username = body.username.trim().to_ascii_lowercase();
    let member = state
        .store()
        .user_by_username(&username)?
        .ok_or_else(|| ApiError::bad("unknown_user_create_the_account_first"))?;
    if member.auth_source == "service" {
        super::service::capped_role(state.store(), &user, &id, role)?;
        // One token carries every team role of the account. A non-admin may
        // only add it to another team when they already own all of its teams,
        // so an owner cannot pull a foreign account into their team and mint a
        // token for the account's other teams.
        if !user.is_admin {
            for membership in state.store().list_user_memberships(&member.id)? {
                if membership.team_id != id
                    && state
                        .store()
                        .role_of(&membership.team_id, &user.id)?
                        .as_deref()
                        != Some("owner")
                {
                    return Err(ApiError::Forbidden);
                }
            }
        }
    }
    state
        .store()
        .grant_manual_membership(&id, &member.id, role.as_str())?;
    Ok((
        StatusCode::CREATED,
        Json(MemberCreatedResponse {
            user_id: member.id,
            role: role.as_str().to_string(),
        }),
    ))
}

pub async fn remove_member(
    State(state): State<Shared>,
    user: AuthUser,
    Path((id, user_id)): Path<(String, String)>,
) -> AppResult<axum::response::Response> {
    gate(&state, &user, &id, Role::Owner)?;
    if user_id == user.id {
        return Err(ApiError::bad("you_cannot_remove_yourself_from_the_team"));
    }
    let db = state.store();
    db.delete_membership(&id, &user_id)?;
    Ok(no_content())
}
#[derive(Serialize)]
#[serde(transparent)]
pub(super) struct OrganizationListResponse(Vec<Organization>);

#[derive(Serialize)]
pub(super) struct OrganizationDetailResponse {
    id: String,
    name: String,
    description: String,
    created_at: String,
    teams: Vec<TeamResponse>,
}
pub async fn list_organizations(
    State(state): State<Shared>,
    user: AuthUser,
) -> AppResult<Json<OrganizationListResponse>> {
    let db = state.store();
    let items = db.list_organizations(&user.id, user.is_admin)?;
    Ok(Json(OrganizationListResponse(items)))
}

pub async fn create_organization(
    State(state): State<Shared>,
    user: AuthUser,
    ApiJson(body): ApiJson<OrganizationBody>,
) -> AppResult<(StatusCode, Json<Organization>)> {
    if !user.is_admin {
        return Err(ApiError::Forbidden);
    }
    let name = require_name(&body.name)?;
    let id = Uuid::new_v4().to_string();
    let db = state.store();
    db.insert_organization(&id, &name, &require_description(&body.description)?)?;
    let item = db.organization(&id)?.ok_or(ApiError::NotFound)?;
    Ok((StatusCode::CREATED, Json(item)))
}

pub async fn get_organization(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<OrganizationDetailResponse>> {
    let db = state.store();
    let item = db.organization(&id)?.ok_or(ApiError::NotFound)?;
    if !user.is_admin
        && !db
            .list_organizations(&user.id, false)?
            .iter()
            .any(|org| org.id == id)
    {
        return Err(ApiError::Forbidden);
    }
    let teams = db.teams_in_organization(&id)?;
    Ok(Json(OrganizationDetailResponse {
        id: item.id,
        name: item.name,
        description: item.description,
        created_at: item.created_at,
        teams: teams.iter().map(TeamResponse::new).collect(),
    }))
}

pub async fn update_organization(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<OrganizationBody>,
) -> AppResult<Json<Organization>> {
    if !user.is_admin {
        return Err(ApiError::Forbidden);
    }
    let name = require_name(&body.name)?;
    let db = state.store();
    db.update_organization(&id, &name, &require_description(&body.description)?)?;
    let item = db.organization(&id)?.ok_or(ApiError::NotFound)?;
    Ok(Json(item))
}
