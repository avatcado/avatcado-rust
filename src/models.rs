use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Successful API response. A completed registry check may have `valid == false`.
#[derive(Clone)]
#[non_exhaustive]
pub struct Response<T, M> {
    pub data: T,
    pub meta: M,
    pub status: u16,
    pub rate_limit: RateLimit,
}

impl<T, M> std::fmt::Debug for Response<T, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
pub(crate) struct Envelope<T, M> {
    pub data: T,
    pub meta: M,
    #[serde(flatten)]
    pub extras: BTreeMap<String, serde::de::IgnoredAny>,
}

// Serde rejects duplicate known fields. Also reject mixed outcomes and case aliases.
pub(crate) fn unambiguous(extras: &BTreeMap<String, serde::de::IgnoredAny>) -> bool {
    !extras.keys().any(|key| {
        ["meta", "data", "error"]
            .iter()
            .any(|name| key.eq_ignore_ascii_case(name))
    })
}

/// Quota and burst headers can be absent, especially on test validations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RateLimit {
    pub limit: Option<u64>,
    pub remaining: Option<u64>,
    pub reset: Option<OffsetDateTime>,
    pub burst_limit: Option<u64>,
    pub burst_remaining: Option<u64>,
    pub retry_after: Option<Duration>,
}

impl RateLimit {
    pub(crate) fn parse(headers: &BTreeMap<String, String>) -> Self {
        let value = |name: &str| {
            headers
                .get(name)
                .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|v| v.parse().ok())
        };
        Self {
            limit: value("x-ratelimit-limit"),
            remaining: value("x-ratelimit-remaining"),
            reset: headers
                .get("x-ratelimit-reset")
                .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok()),
            burst_limit: value("x-burst-limit"),
            burst_remaining: value("x-burst-remaining"),
            retry_after: headers.get("retry-after").and_then(|s| {
                value("retry-after").map(Duration::from_secs).or_else(|| {
                    httpdate::parse_http_date(s)
                        .ok()
                        .map(|d| d.duration_since(SystemTime::now()).unwrap_or_default())
                })
            }),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Company {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

/// Future registry statuses remain visible as `Unknown`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SourceStatus {
    Live,
    Cached,
    Unavailable,
    Degraded,
    Fallback,
    #[serde(untagged)]
    Unknown(String),
}

/// Answers for VAT and Australian GST. Only the server can issue a consultation number.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct VatValidation {
    pub valid: bool,
    pub vat_number: String,
    pub country_code: String,
    #[serde(deserialize_with = "nullable")]
    pub company: Option<Company>,
    #[serde(with = "time::serde::rfc3339")]
    pub requested_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consultation_number: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct VatMeta {
    pub request_id: String,
    pub source: String,
    pub source_status: SourceStatus,
    pub cached: bool,
    pub stale: bool,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub cached_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(rename = "request_duration_ms", with = "millis")]
    pub request_duration: Duration,
}

// Presence matters for a required field whose explicit null value has meaning.
pub(crate) fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(input)
}

pub(crate) mod millis {
    use super::*;
    pub fn serialize<S: Serializer>(value: &Duration, output: S) -> Result<S::Ok, S::Error> {
        output.serialize_u128(value.as_millis())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Duration, D::Error> {
        u64::deserialize(input).map(Duration::from_millis)
    }
}

redacted!(Company, SourceStatus, VatValidation, VatMeta);
