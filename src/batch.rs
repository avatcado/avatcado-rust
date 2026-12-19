use crate::{
    Request, RequestMeta, SourceStatus, Vat, VatOptions, VatValidation,
    models::{millis, nullable},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use time::OffsetDateTime;

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BatchMeta {
    pub request_id: String,
    #[serde(rename = "request_duration_ms", with = "millis")]
    pub request_duration: Duration,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}
redacted!(BatchMeta);

/// Older batch callbacks can lack some or all registry metadata.
#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ItemMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_status: Option<SourceStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "time::serde::rfc3339::option"
    )]
    pub cached_at: Option<OffsetDateTime>,
}
redacted!(ItemMeta);

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ItemError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vat_number: Option<String>,
}
redacted!(ItemError);

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FailedMeta {
    pub vat_number: String,
}
redacted!(FailedMeta);

#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged, try_from = "ItemFields")]
#[non_exhaustive]
pub enum BatchItem {
    Checked {
        data: Box<VatValidation>,
        meta: ItemMeta,
    },
    Failed {
        error: ItemError,
        meta: FailedMeta,
    },
}
redacted!(BatchItem);

#[derive(Deserialize)]
struct ItemFields {
    data: Option<VatValidation>,
    error: Option<ItemError>,
    meta: serde_json::Value,
}
impl TryFrom<ItemFields> for BatchItem {
    type Error = &'static str;
    fn try_from(raw: ItemFields) -> Result<Self, Self::Error> {
        match (raw.data, raw.error) {
            (Some(data), None) => Ok(Self::Checked {
                data: Box::new(data),
                meta: serde_json::from_value(raw.meta).map_err(|_| "invalid item metadata")?,
            }),
            (None, Some(error)) => Ok(Self::Failed {
                error,
                meta: serde_json::from_value(raw.meta).map_err(|_| "missing failure metadata")?,
            }),
            _ => Err("expected one outcome per item"),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BatchSummary {
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
}
redacted!(BatchSummary);

impl BatchSummary {
    pub(crate) fn matches(&self, items: &[BatchItem]) -> bool {
        let checked = items
            .iter()
            .filter(|x| matches!(x, BatchItem::Checked { .. }))
            .count();
        self.total == items.len()
            && self.succeeded == checked
            && self.failed == items.len() - checked
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "BatchFields")]
#[non_exhaustive]
pub struct VatBatch {
    pub results: Vec<BatchItem>,
    pub summary: BatchSummary,
}
redacted!(VatBatch);

#[derive(Deserialize)]
struct BatchFields {
    results: Vec<BatchItem>,
    summary: BatchSummary,
}
impl TryFrom<BatchFields> for VatBatch {
    type Error = &'static str;
    fn try_from(raw: BatchFields) -> Result<Self, Self::Error> {
        if !raw.summary.matches(&raw.results) {
            return Err("invalid batch summary");
        }
        for item in &raw.results {
            if let BatchItem::Checked { meta, .. } = item
                && (meta.source.is_none()
                    || meta.source_status.is_none()
                    || meta.stale.is_none()
                    || meta.cached.is_none())
            {
                return Err("incomplete registry details");
            }
        }
        Ok(Self {
            results: raw.results,
            summary: raw.summary,
        })
    }
}

/// The job's request ID is separate from the HTTP request trace.
#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Submission {
    pub request_id: String,
    pub status: String,
    pub vat_number: String,
}
redacted!(Submission);

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RejectedItem {
    pub vat_number: String,
    pub error: ItemError,
}
redacted!(RejectedItem);

/// An all-rejected submission has no job ID and sends no callback.
#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "SubmissionFields")]
#[non_exhaustive]
pub struct BatchSubmission {
    pub batch_id: Option<String>,
    pub status: String,
    pub total: usize,
    pub accepted: usize,
    pub rejected: Vec<RejectedItem>,
}
redacted!(BatchSubmission);

#[derive(Deserialize)]
struct SubmissionFields {
    #[serde(deserialize_with = "nullable")]
    batch_id: Option<String>,
    status: String,
    total: usize,
    accepted: usize,
    rejected: Vec<RejectedItem>,
}
impl TryFrom<SubmissionFields> for BatchSubmission {
    type Error = &'static str;
    fn try_from(raw: SubmissionFields) -> Result<Self, Self::Error> {
        if raw.total.checked_sub(raw.accepted) != Some(raw.rejected.len())
            || raw.batch_id.is_none() != (raw.accepted == 0)
        {
            return Err("invalid submission summary");
        }
        Ok(Self {
            batch_id: raw.batch_id,
            status: raw.status,
            total: raw.total,
            accepted: raw.accepted,
            rejected: raw.rejected,
        })
    }
}

impl Vat<'_> {
    /// Preserves the order and duplicates in a group of one through fifty numbers.
    pub fn validate_batch<I, S>(&self, numbers: I) -> Request<VatBatch, BatchMeta, VatOptions>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let values: Vec<String> = numbers.into_iter().take(51).map(Into::into).collect();
        let mut call = self
            .0
            .request("batchValidateVatNumbers", "POST", "/v1/validate/batch");
        call.invalid = values.is_empty() || values.len() > 50;
        call.arg("vat_numbers", values)
    }

    /// Queue a check for delivery to the account webhook. Requires an eligible live key.
    pub fn submit(
        &self,
        number: impl Into<String>,
    ) -> Request<Submission, RequestMeta, VatOptions> {
        let mut call = self
            .0
            .request("asyncValidateVatNumber", "POST", "/v1/validate/async");
        call.expected = 202;
        call.arg("vat_number", number.into())
    }

    /// Queue up to 1,000 items. The server applies the account's plan limit.
    ///
    /// Inspect `BatchSubmission::rejected` immediately, before waiting for a callback.
    pub fn submit_batch<I, S>(
        &self,
        numbers: I,
    ) -> Request<BatchSubmission, RequestMeta, VatOptions>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let values: Vec<String> = numbers.into_iter().take(1001).map(Into::into).collect();
        let mut call = self.0.request(
            "asyncBatchValidateVatNumbers",
            "POST",
            "/v1/validate/async/batch",
        );
        call.invalid = values.is_empty() || values.len() > 1000;
        call.expected = 202;
        call.arg("vat_numbers", values)
    }
}
