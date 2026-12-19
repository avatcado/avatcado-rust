use crate::{
    BatchItem, BatchSummary, Error, ErrorKind, ItemError, RequestMeta, SourceStatus, VatValidation,
    evidence::{batch_item, item_error, present, provenance, registration},
    transport::MAX_BYTES,
    webhooks::valid_id,
};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use time::OffsetDateTime;

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ValidationEventMeta {
    pub request_id: String,
    pub source: String,
    pub source_status: SourceStatus,
    pub cached: bool,
    pub stale: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "time::serde::rfc3339::option"
    )]
    pub cached_at: Option<OffsetDateTime>,
}
redacted!(ValidationEventMeta);

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ValidationFailure {
    pub vat_number: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requester_vat_number: Option<String>,
}
redacted!(ValidationFailure);

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BatchEvent {
    pub batch_id: String,
    pub results: Vec<BatchItem>,
    pub summary: BatchSummary,
}
redacted!(BatchEvent);

/// Authenticated callback data. Deduplicate using the signed job identifier within the account.
#[derive(Clone, Serialize)]
#[serde(tag = "event")]
#[non_exhaustive]
pub enum WebhookEvent {
    #[serde(rename = "validation.completed")]
    ValidationCompleted {
        data: Box<VatValidation>,
        meta: ValidationEventMeta,
        #[serde(with = "time::serde::rfc3339")]
        created_at: OffsetDateTime,
    },
    #[serde(rename = "validation.failed")]
    ValidationFailed {
        data: ValidationFailure,
        error: ItemError,
        meta: RequestMeta,
        #[serde(with = "time::serde::rfc3339")]
        created_at: OffsetDateTime,
    },
    #[serde(rename = "batch.completed")]
    BatchCompleted {
        data: BatchEvent,
        #[serde(with = "time::serde::rfc3339")]
        created_at: OffsetDateTime,
    },
    #[serde(rename = "test")]
    Test {
        data: TestEvent,
        #[serde(with = "time::serde::rfc3339")]
        created_at: OffsetDateTime,
    },
    #[serde(untagged)]
    Unknown(Value),
}

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TestEvent {
    pub message: String,
}
redacted!(TestEvent);

#[derive(Deserialize)]
struct Event {
    event: String,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[serde(rename = "data")]
    _data: serde::de::IgnoredAny,
    error: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct Payload<D> {
    data: D,
}

#[derive(Deserialize)]
struct Completed {
    data: Box<VatValidation>,
    meta: ValidationEventMeta,
}

#[derive(Deserialize)]
struct Failed {
    data: ValidationFailure,
    meta: RequestMeta,
    error: ItemError,
}

fn invalid() -> Error {
    Error::local(ErrorKind::InvalidWebhook, None, false)
}

impl WebhookEvent {
    fn decode(body: &[u8]) -> crate::Result<Self> {
        // Decode typed fields directly from signed bytes. Going through Value would silently
        // discard duplicate fields such as two nested request identifiers.
        fn from<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> crate::Result<T> {
            serde_json::from_slice(bytes).map_err(|_| invalid())
        }
        let Event {
            event,
            created_at,
            error,
            ..
        } = from(body)?;
        if error.is_some()
            && matches!(
                event.as_str(),
                "test" | "validation.completed" | "batch.completed"
            )
        {
            return Err(invalid());
        }
        let signed = match event.as_str() {
            "validation.completed" => {
                let Completed { data, meta } = from(body)?;
                Self::ValidationCompleted {
                    data,
                    meta,
                    created_at,
                }
            }
            "validation.failed" => {
                let Failed { data, error, meta } = from(body)?;
                Self::ValidationFailed {
                    data,
                    error,
                    meta,
                    created_at,
                }
            }
            "batch.completed" => {
                let Payload::<BatchEvent> { data } = from(body)?;
                if !data.summary.matches(&data.results) {
                    return Err(invalid());
                }
                Self::BatchCompleted { data, created_at }
            }
            "test" => Self::Test {
                data: from::<Payload<TestEvent>>(body)?.data,
                created_at,
            },
            _ => Self::Unknown(from(body)?),
        };
        let valid = match &signed {
            Self::ValidationCompleted { data, meta, .. } => {
                valid_id(&meta.request_id)
                    && registration(data)
                    && provenance(
                        &meta.source,
                        &meta.source_status,
                        meta.cached,
                        meta.stale,
                        meta.cached_at.is_some(),
                        false,
                    )
            }
            Self::ValidationFailed {
                data, error, meta, ..
            } => {
                valid_id(&meta.request_id)
                    && present(&data.vat_number)
                    && item_error(error, &data.vat_number)
            }
            Self::BatchCompleted { data, .. } => {
                valid_id(&data.batch_id)
                    && !data.results.is_empty()
                    && data.results.iter().all(|row| batch_item(row, true))
            }
            Self::Test { data, .. } => present(&data.message),
            Self::Unknown(_) => present(&event),
        };
        valid.then_some(signed).ok_or_else(invalid)
    }

    /// Get the signed request or batch ID. Tests and unknown events have no job ID.
    pub fn job_id(&self) -> Option<&str> {
        match self {
            Self::ValidationCompleted { meta, .. } => Some(&meta.request_id),
            Self::ValidationFailed { meta, .. } => Some(&meta.request_id),
            Self::BatchCompleted { data, .. } => Some(&data.batch_id),
            _ => None,
        }
    }
}

/// Verifies HMAC-SHA256 using the timestamp and the original, unmodified body bytes.
#[derive(Clone)]
pub struct WebhookVerifier {
    key: Vec<u8>,
    tolerance: Duration,
}

impl WebhookVerifier {
    /// Use the signing secret from the account webhook configuration.
    pub fn new(secret: impl AsRef<[u8]>) -> crate::Result<Self> {
        if secret.as_ref().is_empty() {
            return Err(Error::argument());
        }
        Ok(Self {
            key: secret.as_ref().to_vec(),
            tolerance: Duration::from_secs(300),
        })
    }

    /// Narrow the default five-minute tolerance in either direction, in whole seconds.
    pub fn tolerance(mut self, value: Duration) -> crate::Result<Self> {
        if value > Duration::from_secs(300) {
            return Err(Error::argument());
        }
        self.tolerance = value;
        Ok(self)
    }

    /// Authenticate the original body at the current time, then decode its event.
    pub fn verify<I, K, V>(&self, body: &[u8], headers: I) -> crate::Result<WebhookEvent>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        self.verify_at(body, headers, SystemTime::now())
    }

    /// Supply a fixed clock only for tests or controlled replay verification.
    pub fn verify_at<I, K, V>(
        &self,
        body: &[u8],
        headers: I,
        now: SystemTime,
    ) -> crate::Result<WebhookEvent>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        if body.len() > MAX_BYTES {
            return Err(invalid());
        }
        let mut current = [None, None];
        let mut legacy = [None, None];
        for (name, value) in headers {
            let slot = match name.as_ref().to_ascii_lowercase().as_str() {
                "x-avatcado-timestamp" => &mut current[0],
                "x-avatcado-signature" => &mut current[1],
                "x-vatly-timestamp" => &mut legacy[0],
                "x-vatly-signature" => &mut legacy[1],
                _ => continue,
            };
            if slot.replace(value.as_ref().to_owned()).is_some() {
                return Err(invalid());
            }
        }
        let pair = if current.iter().any(Option::is_some) {
            current
        } else {
            legacy
        };
        let [Some(timestamp), Some(signature)] = pair else {
            return Err(invalid());
        };
        let seconds = timestamp.parse::<u64>().map_err(|_| invalid())?;
        let clock = now
            .duration_since(UNIX_EPOCH)
            .map_err(|_| invalid())?
            .as_secs();
        if timestamp != seconds.to_string() || clock.abs_diff(seconds) > self.tolerance.as_secs() {
            return Err(invalid());
        }
        let hex = signature.strip_prefix("sha256=").ok_or_else(invalid)?;
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let mut actual = [0; 32];
        for (i, byte) in actual.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| invalid())?;
        }
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).map_err(|_| invalid())?;
        mac.update(timestamp.as_bytes());
        mac.update(b".");
        mac.update(body);
        mac.verify_slice(&actual).map_err(|_| invalid())?;
        WebhookEvent::decode(body)
    }
}
redacted!(WebhookEvent, WebhookVerifier);
