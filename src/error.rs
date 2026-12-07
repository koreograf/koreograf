use std::collections::BTreeMap;

use axum::extract::rejection::{BytesRejection, FailedToBufferBody, JsonRejection};
use axum::extract::{FromRequest, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

pub type AppResult<T> = Result<T, ApiError>;

#[derive(Serialize)]
pub struct ErrorBody {
    error: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    vars: BTreeMap<String, String>,
}

impl ErrorBody {
    pub fn key(key: impl Into<String>) -> Self {
        Self {
            error: key.into(),
            vars: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserMessage {
    pub key: String,
    pub vars: BTreeMap<String, String>,
}

impl std::fmt::Display for UserMessage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.key)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("unauthorized")]
    Unauthorized,
    /// A personal API token whose stored expiry is in the past.
    #[error("the token has expired")]
    TokenExpired,
    /// A read-only personal API token used for a mutating request.
    #[error("the token is read-only")]
    ReadOnlyToken,
    /// A rejected sign-in. The key stays the same for every cause.
    #[error("sign-in failed")]
    SignInFailed,
    #[error("the directory is unreachable")]
    DirectoryUnavailable,
    #[error("forbidden")]
    Forbidden,
    #[error("not found")]
    NotFound,
    #[error("{0}")]
    BadRequest(UserMessage),
    #[error("{0}")]
    Conflict(UserMessage),
    #[error("{0}")]
    Unavailable(UserMessage),
    /// The body is larger than the route limit. The key is still a catalog key.
    #[error("{0}")]
    PayloadTooLarge(UserMessage),
    #[error("the database backend does not support this feature yet")]
    BackendUnavailable,
    #[error("{0}")]
    Internal(String),
}

impl ApiError {
    pub fn bad(message: impl Into<String>) -> Self {
        let message = message.into();
        if let Some((key, raw)) = message.split_once('\u{1f}') {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) {
                let vars = map
                    .into_iter()
                    .filter_map(|(name, value)| value.as_str().map(|item| (name, item.to_string())))
                    .collect();
                return Self::BadRequest(UserMessage {
                    key: key.to_string(),
                    vars,
                });
            }
        }
        Self::BadRequest(UserMessage {
            key: message,
            vars: BTreeMap::new(),
        })
    }

    pub fn bad_vars(
        key: impl Into<String>,
        vars: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Self {
        Self::BadRequest(UserMessage {
            key: key.into(),
            vars: vars
                .into_iter()
                .map(|(name, value)| (name.into(), value.into()))
                .collect(),
        })
    }

    pub fn conflict_vars(
        key: impl Into<String>,
        vars: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Self {
        Self::Conflict(UserMessage {
            key: key.into(),
            vars: vars
                .into_iter()
                .map(|(name, value)| (name.into(), value.into()))
                .collect(),
        })
    }

    pub fn conflict(key: impl Into<String>) -> Self {
        Self::Conflict(UserMessage {
            key: key.into(),
            vars: BTreeMap::new(),
        })
    }

    pub fn unavailable(key: impl Into<String>) -> Self {
        Self::Unavailable(UserMessage {
            key: key.into(),
            vars: BTreeMap::new(),
        })
    }

    pub fn too_large(key: impl Into<String>) -> Self {
        Self::PayloadTooLarge(UserMessage {
            key: key.into(),
            vars: BTreeMap::new(),
        })
    }

    pub fn too_large_vars(
        key: impl Into<String>,
        vars: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Self {
        Self::PayloadTooLarge(UserMessage {
            key: key.into(),
            vars: vars
                .into_iter()
                .map(|(name, value)| (name.into(), value.into()))
                .collect(),
        })
    }
}

pub fn message(key: &str, vars: &[(&str, &str)]) -> String {
    let map: BTreeMap<&str, &str> = vars.iter().copied().collect();
    match serde_json::to_string(&map) {
        Ok(encoded) => format!("{key}\u{1f}{encoded}"),
        Err(_) => key.to_string(),
    }
}

impl From<crate::runner::RunnerError> for ApiError {
    fn from(err: crate::runner::RunnerError) -> Self {
        Self::bad(err.to_string())
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(err: rusqlite::Error) -> Self {
        let msg = err.to_string();
        if msg.contains("UNIQUE") {
            Self::bad("that_name_is_already_used_in_this_team")
        } else if msg.contains("FOREIGN") || msg.contains("constraint") {
            Self::bad("the_entry_is_still_in_use")
        } else {
            Self::Internal(msg)
        }
    }
}

impl From<tokio_postgres::Error> for ApiError {
    fn from(err: tokio_postgres::Error) -> Self {
        if let Some(db) = err.as_db_error() {
            match db.code().code() {
                "23505" => return Self::bad("that_name_is_already_used_in_this_team"),
                "23503" => return Self::bad("the_entry_is_still_in_use"),
                "42501" => {
                    return Self::Internal(
                        "The PostgreSQL user lacks the required rights.".to_string(),
                    );
                }
                _ => {}
            }
        }
        Self::Internal(err.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, key, vars) = match self {
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "sign_in_is_required".to_string(),
                BTreeMap::new(),
            ),
            Self::TokenExpired => (
                StatusCode::UNAUTHORIZED,
                "token_expired".to_string(),
                BTreeMap::new(),
            ),
            Self::ReadOnlyToken => (
                StatusCode::FORBIDDEN,
                "token_is_read_only".to_string(),
                BTreeMap::new(),
            ),
            Self::SignInFailed => (
                StatusCode::UNAUTHORIZED,
                "invalid_username_or_password".to_string(),
                BTreeMap::new(),
            ),
            Self::DirectoryUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "directory_is_unreachable".to_string(),
                BTreeMap::new(),
            ),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                "you_are_not_allowed_to_do_this".to_string(),
                BTreeMap::new(),
            ),
            Self::NotFound => (
                StatusCode::NOT_FOUND,
                "not_found".to_string(),
                BTreeMap::new(),
            ),
            Self::BadRequest(message) => (StatusCode::BAD_REQUEST, message.key, message.vars),
            Self::Conflict(message) => (StatusCode::CONFLICT, message.key, message.vars),
            Self::Unavailable(message) => {
                (StatusCode::SERVICE_UNAVAILABLE, message.key, message.vars)
            }
            Self::PayloadTooLarge(message) => {
                (StatusCode::PAYLOAD_TOO_LARGE, message.key, message.vars)
            }
            Self::BackendUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "this_feature_is_not_available_with_postgresql_yet".to_string(),
                BTreeMap::new(),
            ),
            Self::Internal(detail) => {
                tracing::error!(error = %detail, "internal error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "error.internal".to_string(),
                    BTreeMap::new(),
                )
            }
        };
        let body = ErrorBody { error: key, vars };
        (status, Json(body)).into_response()
    }
}

/// JSON object body.
///
/// A missing content type is `json_body_required`. An empty buffer, broken
/// JSON, a non-object, or a type mismatch is `json_body_invalid`. A field the
/// request type does not support is `json_field_is_not_supported` with the
/// field name in `vars.field`. A body over the limit is `request_too_large`
/// (413).
pub struct ApiJson<T>(pub T);

impl<T, S> FromRequest<S> for ApiJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let value = read_json_value(req, state).await?;
        if !value.is_object() {
            return Err(ApiError::bad("json_body_invalid"));
        }
        serde_json::from_value(value)
            .map(Self)
            .map_err(|err| match unknown_field(&err) {
                Some(field) => {
                    ApiError::bad_vars("json_field_is_not_supported", [("field", field)])
                }
                None => ApiError::bad("json_body_invalid"),
            })
    }
}

fn unknown_field(err: &serde_json::Error) -> Option<String> {
    let text = err.to_string();
    let field = text.strip_prefix("unknown field `")?;
    let (name, _) = field.split_once('`')?;
    Some(name.to_string())
}

/// Any JSON value. Webhook payloads may be an object, an array, or a scalar.
pub struct ApiJsonValue(pub Value);

impl<S> FromRequest<S> for ApiJsonValue
where
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        read_json_value(req, state).await.map(Self)
    }
}

async fn read_json_value<S>(req: Request, state: &S) -> Result<Value, ApiError>
where
    S: Send + Sync,
{
    match Json::<Value>::from_request(req, state).await {
        Ok(Json(value)) => Ok(value),
        Err(rejection) => Err(json_rejection(rejection)),
    }
}

fn json_rejection(rejection: JsonRejection) -> ApiError {
    match rejection {
        JsonRejection::MissingJsonContentType(_) => ApiError::bad("json_body_required"),
        JsonRejection::JsonSyntaxError(_) | JsonRejection::JsonDataError(_) => {
            ApiError::bad("json_body_invalid")
        }
        JsonRejection::BytesRejection(BytesRejection::FailedToBufferBody(
            FailedToBufferBody::LengthLimitError(_),
        )) => ApiError::too_large("request_too_large"),
        JsonRejection::BytesRejection(_) => ApiError::bad("json_body_invalid"),
        _ => ApiError::bad("json_body_invalid"),
    }
}
