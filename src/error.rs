use crate::{RateLimit, evidence::present, models::unambiguous};
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    InvalidArgument,
    InvalidInput,
    Unauthorized,
    Forbidden,
    NotFound,
    RateLimited,
    Unavailable,
    Network,
    Timeout,
    InvalidResponse,
    InvalidWebhook,
    Other,
}

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FieldIssue {
    pub field: String,
    pub message: String,
}

/// Structured server fields can contain identifiers and untrusted text. Keep these out of logs.
#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ErrorInfo {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vat_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requester_vat_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eori_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Vec<FieldIssue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub resets_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade_url: Option<String>,
}

#[derive(Deserialize)]
struct Rejection {
    error: ErrorInfo,
    meta: FailureMeta,
    #[serde(flatten)]
    extras: std::collections::BTreeMap<String, serde::de::IgnoredAny>,
}

impl Rejection {
    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut rejection: Self = serde_json::from_slice(bytes).ok()?;
        let info = &mut rejection.error;
        if !unambiguous(&rejection.extras)
            || !present(&rejection.meta.request_id)
            || !present(&info.message)
        {
            return None;
        }
        let code = &info.code;
        if code.len() > 80
            || !code.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            || !code
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            || ["avat_", "vtly_", "whsec_"]
                .iter()
                .any(|prefix| code.starts_with(prefix))
        {
            info.code = "unknown_error".into();
        }
        info.docs_url = info.docs_url.take().filter(|url| {
            url.strip_prefix("https://docs.avatcado.com/errors/") == Some(info.code.as_str())
        });
        info.upgrade_url = info.upgrade_url.take().filter(|url| {
            matches!(
                url.as_str(),
                "https://avatcado.com/dashboard/billing"
                    | "https://www.avatcado.com/dashboard/billing"
            )
        });
        Some(rejection)
    }
}
#[derive(Deserialize)]
struct FailureMeta {
    request_id: String,
    validation_id: Option<String>,
}

/// Typed client failure. Formatting prints only a category and HTTP status.
#[derive(Clone)]
pub struct Error(Box<Details>);

#[derive(Clone)]
struct Details {
    kind: ErrorKind,
    code: String,
    status: Option<u16>,
    request_id: Option<String>,
    validation_id: Option<String>,
    info: Option<ErrorInfo>,
    retryable: bool,
    limits: RateLimit,
}

impl Error {
    /// Broad failure class for matching retry and user-facing behavior.
    pub fn kind(&self) -> ErrorKind {
        self.0.kind
    }
    /// API or SDK error code. Server-provided strings are untrusted.
    pub fn code(&self) -> &str {
        &self.0.code
    }
    /// HTTP rejection status, if available.
    pub fn status(&self) -> Option<u16> {
        self.0.status
    }
    /// API trace or the original outgoing trace when the request failed locally.
    pub fn request_id(&self) -> Option<&str> {
        self.0.request_id.as_deref()
    }
    /// Validation reference from the rejection metadata, when supplied.
    pub fn validation_id(&self) -> Option<&str> {
        self.0.validation_id.as_deref()
    }
    /// Optional structured API details. May contain private data.
    pub fn info(&self) -> Option<&ErrorInfo> {
        self.0.info.as_ref()
    }
    /// Quota and retry headers parsed from the failed response.
    pub fn rate_limit(&self) -> &RateLimit {
        &self.0.limits
    }
    /// Whether the outcome is eligible for a retry under this request's safety rules.
    pub fn retryable(&self) -> bool {
        self.0.retryable
    }

    pub(crate) fn argument() -> Self {
        Self::local(ErrorKind::InvalidArgument, None, false)
    }

    pub(crate) fn local(kind: ErrorKind, trace: Option<&str>, read: bool) -> Self {
        let code = match kind {
            ErrorKind::Timeout => "timeout",
            ErrorKind::Network => "network_error",
            ErrorKind::InvalidResponse => "invalid_response",
            ErrorKind::InvalidWebhook => "invalid_webhook",
            _ => "invalid_argument",
        };
        Self(Box::new(Details {
            kind,
            code: code.into(),
            status: None,
            request_id: trace.map(str::to_owned),
            validation_id: None,
            info: None,
            retryable: read && matches!(kind, ErrorKind::Network | ErrorKind::Timeout),
            limits: RateLimit::default(),
        }))
    }

    pub(crate) fn malformed(status: u16, trace: &str, limits: RateLimit) -> Self {
        let mut error = Self::local(ErrorKind::InvalidResponse, Some(trace), false);
        error.0.status = Some(status);
        error.0.limits = limits;
        error
    }

    pub(crate) fn http(
        status: u16,
        body: &[u8],
        trace: &str,
        read: bool,
        valid_delay: bool,
        limits: RateLimit,
    ) -> Self {
        let kind = match status {
            400 | 422 => ErrorKind::InvalidInput,
            401 => ErrorKind::Unauthorized,
            403 => ErrorKind::Forbidden,
            404 => ErrorKind::NotFound,
            429 => ErrorKind::RateLimited,
            500..=599 => ErrorKind::Unavailable,
            _ => ErrorKind::Other,
        };
        let (info, request_id, validation_id) = match Rejection::decode(body) {
            Some(raw) => (Some(raw.error), raw.meta.request_id, raw.meta.validation_id),
            None => (None, trace.into(), None),
        };
        let code = info
            .as_ref()
            .map_or_else(|| "unknown_error".into(), |e| e.code.clone());
        let retryable = valid_delay
            && ((read && matches!(status, 502..=504))
                || (status == 429 && code == "burst_limit_exceeded"));
        Self(Box::new(Details {
            kind,
            code,
            status: Some(status),
            request_id: Some(request_id),
            validation_id,
            info,
            retryable,
            limits,
        }))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Avatcado {:?}", self.kind())?;
        if let Some(status) = self.status() {
            write!(f, " (HTTP {status})")?;
        }
        Ok(())
    }
}
impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
impl std::error::Error for Error {}

redacted!(ErrorInfo, FieldIssue);
