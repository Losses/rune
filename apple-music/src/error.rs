//! Error type for the Apple Music client.

use std::result;
use std::time::Duration;

use serde::Deserialize;

/// Result alias used throughout the crate.
pub type Result<T> = result::Result<T, Error>;

/// One entry of the `errors` array in an Apple Music error response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ApiError {
    /// Unique identifier of this error instance.
    #[serde(default)]
    pub id: Option<String>,
    /// Short, human readable title.
    #[serde(default)]
    pub title: Option<String>,
    /// Longer explanation of the problem.
    #[serde(default)]
    pub detail: Option<String>,
    /// HTTP status as a string, as sent by the server.
    #[serde(default)]
    pub status: Option<String>,
    /// Apple's error code, for example `NOT_FOUND`.
    #[serde(default)]
    pub code: Option<String>,
}

/// Errors returned by [`crate::AppleMusicClient`].
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The developer token (or the user token) was rejected even after both
    /// were refreshed once.
    #[error("unauthorized: the developer token or the user token was rejected")]
    Unauthorized,
    /// The server answered 403: the user token is invalid, or the account has
    /// no Apple Music subscription or has not authorised this app.
    #[error("forbidden: no Apple Music subscription, or the app is not authorised")]
    Forbidden,
    /// The server answered 404 with a "client not found" style body. This
    /// happens for a while after an app identifier was registered.
    #[error("the Apple Music client is not registered (yet)")]
    ClientNotRegistered,
    /// The requested resource does not exist.
    #[error("not found: {0}")]
    NotFound(String),
    /// Still rate limited (429) after all retries.
    #[error("rate limited by the server (retry after {retry_after:?})")]
    RateLimited {
        /// Value of the last `Retry-After` header, when it was a number of seconds.
        retry_after: Option<Duration>,
    },
    /// The server kept answering with a 5xx status after all retries.
    #[error("server error {status}")]
    Server {
        /// The last HTTP status.
        status: u16,
        /// Errors parsed from the body, when present.
        errors: Vec<ApiError>,
    },
    /// Any other non-success status.
    #[error("api error {status}: {}", summarize(.errors))]
    Api {
        /// The HTTP status.
        status: u16,
        /// Errors parsed from the body, when present.
        errors: Vec<ApiError>,
    },
    /// A `/v1/me/*` request needs a Music User Token but the token source has none.
    #[error("a music user token is required for this request")]
    MissingUserToken,
    /// The API host is a plain-HTTP address that is not on this machine, so no token is sent.
    #[error("refusing to send tokens to a plain HTTP host; the base URL must use https")]
    InsecureBaseUrl,
    /// The token source failed to produce a token.
    #[error("token source failed: {0}")]
    Token(String),
    /// The HTTP request could not be completed.
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    /// The response body was not the expected JSON.
    #[error("could not decode the response: {0}")]
    Decode(#[from] serde_json::Error),
}

fn summarize(errors: &[ApiError]) -> String {
    errors
        .iter()
        .map(|e| {
            e.detail
                .as_deref()
                .or(e.title.as_deref())
                .unwrap_or("unknown error")
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Maximum number of Apple `errors[].code` entries kept for logging.
const MAX_LOGGED_ERROR_CODES: usize = 8;

/// Maximum length of a single Apple `errors[].code` value accepted for logging.
const MAX_ERROR_CODE_LEN: usize = 64;

/// Parses the `errors` array out of a response body, ignoring anything unparsable.
pub(crate) fn parse_errors(body: &[u8]) -> Vec<ApiError> {
    #[derive(Deserialize)]
    struct Body {
        #[serde(default)]
        errors: Vec<ApiError>,
    }
    serde_json::from_slice::<Body>(body)
        .map(|b| b.errors)
        .unwrap_or_default()
}

/// Extracts a bounded, sanitized list of Apple `errors[].code` values safe to log.
///
/// Only short ASCII code tokens (`[A-Za-z0-9_-]`) are kept so unexpected server
/// payloads cannot leak free-text messages, tokens, or control characters.
pub fn sanitize_error_codes(errors: &[ApiError]) -> Vec<String> {
    let mut codes = Vec::new();
    for error in errors {
        let Some(code) = error.code.as_deref() else {
            continue;
        };
        let code = code.trim();
        if code.is_empty()
            || code.len() > MAX_ERROR_CODE_LEN
            || !code
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            continue;
        }
        if !codes.iter().any(|existing| existing == code) {
            codes.push(code.to_owned());
            if codes.len() == MAX_LOGGED_ERROR_CODES {
                break;
            }
        }
    }
    codes
}

/// Whether a 404 body looks like Apple's answer for an unregistered client.
pub(crate) fn is_client_not_registered(errors: &[ApiError]) -> bool {
    errors.iter().any(|e| {
        [e.title.as_deref(), e.detail.as_deref()]
            .into_iter()
            .flatten()
            .any(|t| {
                let t = t.to_ascii_lowercase();
                t.contains("client not found") || t.contains("client not registered")
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_error_codes_keeps_valid_unique_codes_and_bounds_output() {
        let mut errors: Vec<ApiError> = vec![
            ApiError {
                code: Some("UNAUTHORIZED".into()),
                detail: Some("secret detail".into()),
                ..ApiError::default()
            },
            ApiError {
                code: Some(" 40100 ".into()),
                ..ApiError::default()
            },
            ApiError {
                code: Some("UNAUTHORIZED".into()),
                ..ApiError::default()
            },
            ApiError {
                code: Some("ACCESS-DENIED".into()),
                ..ApiError::default()
            },
            ApiError {
                code: Some("Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig".into()),
                ..ApiError::default()
            },
            ApiError {
                code: Some("bad\ncode".into()),
                ..ApiError::default()
            },
            ApiError {
                code: Some("a".repeat(MAX_ERROR_CODE_LEN + 1)),
                ..ApiError::default()
            },
            ApiError {
                code: Some("   ".into()),
                ..ApiError::default()
            },
        ];
        for i in 0..12 {
            errors.push(ApiError {
                code: Some(format!("CODE_{i}")),
                ..ApiError::default()
            });
        }

        let codes = sanitize_error_codes(&errors);
        assert_eq!(codes.len(), MAX_LOGGED_ERROR_CODES);
        assert_eq!(
            codes,
            vec![
                "UNAUTHORIZED",
                "40100",
                "ACCESS-DENIED",
                "CODE_0",
                "CODE_1",
                "CODE_2",
                "CODE_3",
                "CODE_4",
            ]
        );
    }
}
