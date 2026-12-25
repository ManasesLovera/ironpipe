//! The shared API error format and JSON request extractor.
//!
//! Every error response has the shape described in `plan/ARCHITECTURE.md`:
//!
//! ```json
//! {
//!   "error": {
//!     "code": "validation_failed",
//!     "message": "The workflow has 1 problem.",
//!     "run_id": null,
//!     "issues": []
//!   }
//! }
//! ```

use axum::{
    Json,
    extract::{FromRequest, Request, rejection::JsonRejection},
    http::{HeaderValue, StatusCode, header::RETRY_AFTER},
    response::{IntoResponse, Response},
};
use ironpipe_core::Issue;
use ironpipe_core::store::StoreError;
use serde::{Serialize, de::DeserializeOwned};

use crate::secrets::SecretsError;

/// The outer error envelope.
#[derive(Debug, Serialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

/// The fields of the shared error format.
#[derive(Debug, Serialize)]
struct ErrorBody {
    code: String,
    message: String,
    run_id: Option<String>,
    issues: Vec<Issue>,
}

/// A failed API request, rendered in the shared error format.
#[derive(Debug)]
pub(crate) struct ApiError {
    status: StatusCode,
    code: String,
    message: String,
    run_id: Option<String>,
    issues: Vec<Issue>,
    retry_after: Option<u64>,
}

impl ApiError {
    /// A new error.
    pub(crate) fn new(
        status: StatusCode,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
            run_id: None,
            issues: Vec::new(),
            retry_after: None,
        }
    }

    /// A 400 malformed request.
    pub(crate) fn malformed(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "malformed_request", message.into())
    }

    /// A 401 not-signed-in error.
    pub(crate) fn unauthenticated() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "Sign in to continue.",
        )
    }

    /// A 401 wrong-password error.
    pub(crate) fn wrong_password() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "wrong_password",
            "That password is not correct. Try again.",
        )
    }

    /// A 403 forbidden error.
    pub(crate) fn forbidden(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, code, message)
    }

    /// A 404 missing record or page.
    pub(crate) fn not_found(entity: &str) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("The {entity} was not found."),
        )
    }

    /// A 409 conflict.
    pub(crate) fn conflict(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }

    /// A 413 body-too-large error.
    pub(crate) fn body_too_large() -> Self {
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "body_too_large",
            "The request body is too large.",
        )
    }

    /// A 422 validation error with field issues.
    pub(crate) fn validation(message: impl Into<String>, issues: Vec<Issue>) -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_failed",
            message,
        )
        .with_issues(issues)
    }

    /// A 422 validation error with one field issue.
    pub(crate) fn field(path: &str, message: impl Into<String>) -> Self {
        Self::validation(
            "Fix the highlighted field and try again.",
            vec![Issue {
                path: path.to_owned(),
                node_id: None,
                message: message.into(),
            }],
        )
    }

    /// A 429 rate-limit error.
    pub(crate) fn rate_limited(retry_after_secs: u64) -> Self {
        let message = if retry_after_secs <= 1 {
            "Too many attempts. Try again in 1 second.".to_owned()
        } else {
            format!("Too many attempts. Try again in {retry_after_secs} seconds.")
        };
        let mut error = Self::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", message);
        error.retry_after = Some(retry_after_secs.max(1));
        error
    }

    /// A 500 internal error. The detail is logged and never returned.
    pub(crate) fn internal(detail: impl std::fmt::Display) -> Self {
        tracing::error!("internal error: {detail}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "The server could not complete the request. Check the server log.",
        )
    }

    /// Adds issues to the response.
    pub(crate) fn with_issues(mut self, issues: Vec<Issue>) -> Self {
        self.issues = issues;
        self
    }

    /// Attaches the run ID of a failed webhook, as the contract requires.
    #[allow(dead_code, reason = "used by the webhook tasks")]
    pub(crate) fn with_run_id(mut self, run_id: impl ToString) -> Self {
        self.run_id = Some(run_id.to_string());
        self
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let envelope = ErrorEnvelope {
            error: ErrorBody {
                code: self.code,
                message: self.message,
                run_id: self.run_id,
                issues: self.issues,
            },
        };
        let mut response = Json(envelope).into_response();
        *response.status_mut() = self.status;
        if let Some(seconds) = self.retry_after {
            response.headers_mut().insert(
                RETRY_AFTER,
                HeaderValue::from_str(&seconds.to_string())
                    .unwrap_or_else(|_| HeaderValue::from_static("60")),
            );
        }
        response
    }
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::NotFound { entity, .. } => Self::not_found(entity),
            StoreError::AlreadyExists(what) => {
                Self::conflict("already_exists", format!("The {what} already exists."))
            }
            StoreError::Conflict(message) => Self::conflict("conflict", message),
            StoreError::RevisionConflict { current } => Self::conflict(
                "revision_conflict",
                format!("The workflow was changed elsewhere; the current revision is {current}."),
            ),
            StoreError::PathConflict {
                path,
                workflow_name,
                ..
            } => Self::conflict(
                "path_conflict",
                format!("The path {path:?} is already used by {workflow_name:?}."),
            ),
            StoreError::Backend(detail) => Self::internal(detail),
        }
    }
}

impl From<SecretsError> for ApiError {
    fn from(error: SecretsError) -> Self {
        Self::internal(error)
    }
}

/// JSON request body that reports failures in the shared error format.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ApiJson<T>(pub(crate) T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(request, state).await {
            Ok(Json(value)) => Ok(Self(value)),
            Err(rejection) => Err(map_json_rejection(rejection)),
        }
    }
}

fn map_json_rejection(rejection: JsonRejection) -> ApiError {
    match rejection {
        JsonRejection::JsonSyntaxError(_) => {
            ApiError::malformed("The request body is not valid JSON.")
        }
        JsonRejection::JsonDataError(_) => {
            ApiError::malformed("The request body does not have the expected shape.")
        }
        JsonRejection::MissingJsonContentType(_) => {
            ApiError::malformed("Send the request as JSON with Content-Type: application/json.")
        }
        JsonRejection::BytesRejection(inner) => {
            if inner.status() == StatusCode::PAYLOAD_TOO_LARGE {
                ApiError::body_too_large()
            } else {
                ApiError::malformed("The request body could not be read.")
            }
        }
        other => {
            if other.status() == StatusCode::PAYLOAD_TOO_LARGE {
                ApiError::body_too_large()
            } else {
                ApiError::malformed("The request body could not be read.")
            }
        }
    }
}
