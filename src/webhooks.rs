use crate::{
    Client, Request, RequestMeta,
    models::{millis, nullable},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};
use time::OffsetDateTime;
use uuid::Uuid;

/// Account-wide configuration. Protect the signing secret in a backend secret store.
#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WebhookConfig {
    pub url: String,
    pub signing_secret: String,
    pub enabled: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}
redacted!(WebhookConfig);

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DeletedWebhook {
    pub deleted: bool,
}
redacted!(DeletedWebhook);

/// Check success and the receiver status even after an HTTP 200 from the API.
#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WebhookAttempt {
    pub success: bool,
    #[serde(deserialize_with = "nullable")]
    pub status_code: Option<u16>,
    #[serde(rename = "duration_ms", with = "millis")]
    pub duration: Duration,
}
redacted!(WebhookAttempt);

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DeliverySummary {
    pub id: String,
    pub event_type: String,
    pub url: String,
    pub success: bool,
    #[serde(deserialize_with = "nullable")]
    pub response_status: Option<u16>,
    #[serde(deserialize_with = "nullable")]
    pub duration_ms: Option<u64>,
    pub attempt_number: u32,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}
redacted!(DeliverySummary);

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DeliveryPage {
    pub deliveries: Vec<DeliverySummary>,
    pub has_more: bool,
}
redacted!(DeliveryPage);

impl DeliveryPage {
    /// Use the last delivery ID with the same filters when another page is available.
    pub fn next_cursor(&self) -> Option<&str> {
        self.deliveries
            .last()
            .filter(|_| self.has_more)
            .map(|d| d.id.as_str())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WebhookDelivery {
    #[serde(flatten)]
    pub summary: DeliverySummary,
    pub request_headers: BTreeMap<String, String>,
    pub request_payload: serde_json::Map<String, serde_json::Value>,
    #[serde(deserialize_with = "nullable")]
    pub response_body: Option<String>,
}
redacted!(WebhookDelivery);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryStatus {
    Success,
    Failed,
}
#[derive(Debug)]
pub struct Webhooks<'a>(&'a Client);
#[derive(Debug)]
pub struct DeliveryOptions(());
#[derive(Debug)]
pub struct ConfigOptions(());

impl Client {
    /// Manage account-wide webhook settings and deliveries. Test keys share these settings.
    pub fn webhooks(&self) -> Webhooks<'_> {
        Webhooks(self)
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 36
        && Uuid::parse_str(id).is_ok_and(|value| value.to_string().eq_ignore_ascii_case(id))
}

impl Webhooks<'_> {
    /// Retrieve the account endpoint and its signing secret.
    pub fn get_config(&self) -> Request<WebhookConfig, RequestMeta> {
        self.0
            .request("getWebhookConfig", "GET", "/v1/webhooks/config")
    }

    /// Create or replace the endpoint. Use `.enabled(false)` to keep delivery disabled.
    pub fn put_config(
        &self,
        url: impl Into<String>,
    ) -> Request<WebhookConfig, RequestMeta, ConfigOptions> {
        self.0
            .request("putWebhookConfig", "PUT", "/v1/webhooks/config")
            .arg("url", url.into())
    }

    /// Remove the endpoint and signing secret. Delivery history is retained.
    pub fn delete_config(&self) -> Request<DeletedWebhook, RequestMeta> {
        self.0
            .request("deleteWebhookConfig", "DELETE", "/v1/webhooks/config")
    }

    /// Sends a real delivery to the current account endpoint, including with a test key.
    pub fn test(&self) -> Request<WebhookAttempt, RequestMeta> {
        self.0.request("testWebhook", "POST", "/v1/webhooks/test")
    }

    /// Fetch newest deliveries first. Narrow the request by status, cursor or limit.
    pub fn list_deliveries(&self) -> Request<DeliveryPage, RequestMeta, DeliveryOptions> {
        self.0
            .request("listWebhookDeliveries", "GET", "/v1/webhooks/deliveries")
    }

    /// Read a historical exchange by UUID. The payload and recipient response are sensitive.
    pub fn get_delivery(&self, id: impl AsRef<str>) -> Request<WebhookDelivery, RequestMeta> {
        let id = id.as_ref();
        let mut call = self.0.request(
            "getWebhookDelivery",
            "GET",
            format!("/v1/webhooks/deliveries/{id}"),
        );
        call.invalid = !valid_id(id);
        call
    }

    /// Resends an event to the current destination. Check the recipient before replaying.
    pub fn replay(&self, id: impl AsRef<str>) -> Request<WebhookAttempt, RequestMeta> {
        let id = id.as_ref();
        let mut call = self.0.request(
            "replayWebhookDelivery",
            "POST",
            format!("/v1/webhooks/deliveries/{id}/replay"),
        );
        call.invalid = !valid_id(id);
        call
    }
}

impl Request<WebhookConfig, RequestMeta, ConfigOptions> {
    /// Omit this option to enable the URL, even on an update.
    pub fn enabled(self, value: bool) -> Self {
        self.arg("enabled", value)
    }
}

impl Request<DeliveryPage, RequestMeta, DeliveryOptions> {
    /// Select a page size from 1 through 50, defaulting to 20.
    pub fn limit(mut self, value: u8) -> Self {
        self.invalid |= !(1..=50).contains(&value);
        self.arg("limit", value)
    }
    /// Start after this delivery UUID. See [`DeliveryPage::next_cursor`].
    pub fn cursor(mut self, id: impl Into<String>) -> Self {
        let value = id.into();
        self.invalid |= !valid_id(&value);
        self.arg("cursor", value)
    }
    /// Include only successful or failed attempts.
    pub fn status(self, value: DeliveryStatus) -> Self {
        self.arg(
            "status",
            match value {
                DeliveryStatus::Success => "success",
                DeliveryStatus::Failed => "failed",
            },
        )
    }
}
