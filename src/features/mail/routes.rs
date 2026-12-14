use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::service::{spawn_test, validate_recipients};
use crate::db::MailDelivery;
use crate::error::{ApiError, ApiJson, AppResult};
use crate::features::identity::AuthUser;
use crate::Shared;

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/mail/status", get(mail_status))
        .route("/mail/test", post(test_mail))
        .route("/mail/deliveries", get(list_mail_deliveries))
}

#[derive(Serialize)]
struct MailStatusResponse {
    configured: bool,
}

async fn mail_status(State(state): State<Shared>, _user: AuthUser) -> Json<MailStatusResponse> {
    Json(MailStatusResponse {
        configured: state.cfg.smtp.is_some(),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestMailBody {
    recipient: String,
}

#[derive(Serialize)]
struct TestMailResponse {
    id: String,
    status: &'static str,
}

async fn test_mail(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    ApiJson(body): ApiJson<TestMailBody>,
) -> AppResult<(StatusCode, Json<TestMailResponse>)> {
    if !user.is_admin {
        return Err(ApiError::Forbidden);
    }
    let recipients = validate_recipients(std::slice::from_ref(&body.recipient))?;
    let recipient = recipients
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::bad_vars("email_address_is_invalid", [("address", "")]))?;
    if state.cfg.smtp.is_none() {
        return Err(ApiError::bad("smtp_is_not_configured"));
    }
    let team_id = headers
        .get("x-team-id")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let id = Uuid::new_v4().to_string();
    spawn_test(&state, team_id, recipient, id.clone())?;
    Ok((
        StatusCode::ACCEPTED,
        Json(TestMailResponse {
            id,
            status: "pending",
        }),
    ))
}

#[derive(Deserialize, Default)]
pub struct MailDeliveriesQuery {
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_mail_deliveries(
    State(state): State<Shared>,
    headers: HeaderMap,
    user: AuthUser,
    Query(query): Query<MailDeliveriesQuery>,
) -> AppResult<Json<Vec<MailDelivery>>> {
    if !user.is_admin {
        return Err(ApiError::Forbidden);
    }
    let team_id = headers
        .get("x-team-id")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    Ok(Json(state.store().list_mail_deliveries(team_id, limit)?))
}
