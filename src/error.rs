use std::collections::BTreeMap;

use laravel::errors::Status;
use laravel::http::client;

/// Why a call to Byl failed.
///
/// Every variant renders as `502` when a handler returns it unhandled (`503` while Byl isn't
/// configured): the failure is Byl's or the network's, not the visitor's.
#[derive(Debug, thiserror::Error, Status)]
pub enum Error {
    /// A setting the request needs is empty: the token, or the project's id.
    #[error("Byl is not configured: set {0}")]
    #[status(503)]
    NotConfigured(&'static str),
    /// Byl answered `404`: no such object in the project.
    #[error("Byl has no such object")]
    #[status(502)]
    NotFound,
    /// Byl answered with another status outside `2xx`.
    #[error("Byl responded {}: {}", .0.status, .0.message)]
    #[status(502)]
    Status(Box<ApiError>),
    /// No response arrived (connection, TLS, timeout), or its body wasn't the expected JSON.
    #[error("the request to Byl failed: {0}")]
    #[status(502)]
    Request(#[from] client::Error),
}

/// A response outside `2xx`, other than `404`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApiError {
    pub status: u16,
    /// Byl's `message`, or a description of the request when it sent none.
    pub message: String,
    /// Byl's domain error code (`{"error": "already_settled"}`), when it sent one.
    pub code: Option<String>,
    /// Laravel's validation errors (`422`): field to messages.
    pub errors: BTreeMap<String, Vec<String>>,
    /// `Retry-After` of a `429`, in seconds.
    pub retry_after: Option<u64>,
}

impl Error {
    /// The HTTP status Byl answered with, `404` included.
    pub fn status(&self) -> Option<u16> {
        match self {
            Error::NotFound => Some(404),
            Error::Status(error) => Some(error.status),
            _ => None,
        }
    }

    pub fn api_error(&self) -> Option<&ApiError> {
        match self {
            Error::Status(error) => Some(error),
            _ => None,
        }
    }

    pub fn is_not_found(&self) -> bool {
        matches!(self, Error::NotFound)
    }

    /// `401`: the token is wrong or revoked.
    pub fn is_unauthenticated(&self) -> bool {
        self.status() == Some(401)
    }

    /// `403`: the token may not do this.
    pub fn is_forbidden(&self) -> bool {
        self.status() == Some(403)
    }

    /// `409`: the object's state doesn't allow it, such as cancelling a canceled subscription.
    pub fn is_conflict(&self) -> bool {
        self.status() == Some(409)
    }

    /// `422`: Byl rejected the input; see [`errors`](Self::errors).
    pub fn is_validation(&self) -> bool {
        self.status() == Some(422)
    }

    /// `429`: too many requests; see [`retry_after`](Self::retry_after).
    pub fn is_rate_limited(&self) -> bool {
        self.status() == Some(429)
    }

    pub fn is_server_error(&self) -> bool {
        self.status().is_some_and(|status| status >= 500)
    }

    /// No response arrived, or it timed out.
    pub fn is_connection(&self) -> bool {
        matches!(self, Error::Request(client::Error::Connection(_)))
    }

    /// Byl's domain error code, such as `already_settled`.
    pub fn code(&self) -> Option<&str> {
        self.api_error()?.code.as_deref()
    }

    /// The validation errors of a `422`, field to messages; empty otherwise.
    pub fn errors(&self) -> &BTreeMap<String, Vec<String>> {
        static NONE: std::sync::OnceLock<BTreeMap<String, Vec<String>>> = std::sync::OnceLock::new();

        self.api_error()
            .map_or_else(|| NONE.get_or_init(BTreeMap::new), |error| &error.errors)
    }

    /// Whether Byl rejected `field` as invalid.
    pub fn is_invalid(&self, field: &str) -> bool {
        self.error_for(field).is_some()
    }

    /// The first message Byl gave for `field`.
    pub fn error_for(&self, field: &str) -> Option<&str> {
        self.errors().get(field)?.first().map(String::as_str)
    }

    /// The first validation message of any field.
    pub fn first_error(&self) -> Option<&str> {
        self.errors()
            .values()
            .find_map(|messages| messages.first())
            .map(String::as_str)
    }

    /// How many seconds a `429` asked to wait.
    pub fn retry_after(&self) -> Option<u64> {
        self.api_error()?.retry_after
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
