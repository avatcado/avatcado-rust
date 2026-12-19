//! Cross-field invariants that a type-correct wire response can still violate.
use crate::{
    BatchItem, BatchMeta, BatchSubmission, DeletedWebhook, DeliveryPage, DeliverySummary, EoriMeta,
    EoriValidation, ItemError, RatesMeta, RequestMeta, SourceStatus, Submission, VatBatch, VatMeta,
    VatRates, VatValidation, WebhookAttempt, WebhookConfig, WebhookDelivery, webhooks::valid_id,
};

/// Bound at request construction so the public send method stays generic.
pub(crate) trait Evidence<M> {
    fn valid(&self, meta: &M, submitted: Option<usize>) -> bool;
}

pub(crate) fn present(value: &str) -> bool {
    !value.trim().is_empty()
}

fn country(value: &str) -> bool {
    value.len() == 2 && value.bytes().all(|b| b.is_ascii_alphabetic())
}

pub(crate) fn registration(data: &VatValidation) -> bool {
    present(&data.vat_number) && country(&data.country_code)
}

pub(crate) fn provenance(
    source: &str,
    status: &SourceStatus,
    cached: bool,
    stale: bool,
    dated: bool,
    eori: bool,
) -> bool {
    if !present(source) || cached != dated || (stale && !cached) {
        return false;
    }
    match status {
        SourceStatus::Live => !cached,
        SourceStatus::Cached => cached && !stale,
        SourceStatus::Unavailable => cached,
        SourceStatus::Degraded => !eori && cached,
        SourceStatus::Fallback => !eori && !cached,
        SourceStatus::Unknown(value) => present(value),
    }
}

impl Evidence<VatMeta> for VatValidation {
    fn valid(&self, meta: &VatMeta, _: Option<usize>) -> bool {
        registration(self)
            && present(&meta.request_id)
            && matches!(meta.mode.as_deref(), None | Some("test"))
            && provenance(
                &meta.source,
                &meta.source_status,
                meta.cached,
                meta.stale,
                meta.cached_at.is_some(),
                false,
            )
    }
}

impl Evidence<EoriMeta> for EoriValidation {
    fn valid(&self, meta: &EoriMeta, _: Option<usize>) -> bool {
        present(&self.eori_number)
            && country(&self.country_code)
            && present(&meta.request_id)
            && matches!(meta.mode.as_deref(), None | Some("test"))
            && provenance(
                &meta.source,
                &meta.source_status,
                meta.cached,
                meta.stale,
                meta.cached_at.is_some(),
                true,
            )
    }
}

pub(crate) fn item_error(error: &ItemError, number: &str) -> bool {
    present(&error.code)
        && present(&error.message)
        && error
            .vat_number
            .as_deref()
            .is_none_or(|value| value == number)
}

pub(crate) fn batch_item(row: &BatchItem, historical: bool) -> bool {
    match row {
        BatchItem::Failed { error, meta } => item_error(error, &meta.vat_number),
        BatchItem::Checked { data, meta } => {
            if !registration(data) {
                return false;
            }
            match (&meta.source, &meta.source_status, meta.cached, meta.stale) {
                (Some(source), Some(status), Some(cached), Some(stale)) => provenance(
                    source,
                    status,
                    cached,
                    stale,
                    meta.cached_at.is_some(),
                    false,
                ),
                // Old signed batches may omit fields that direct requests always supply.
                _ => {
                    historical
                        && meta.source.as_deref().is_none_or(present)
                        && !(meta.cached == Some(false)
                            && (meta.cached_at.is_some() || meta.stale == Some(true)))
                }
            }
        }
    }
}

impl Evidence<BatchMeta> for VatBatch {
    fn valid(&self, meta: &BatchMeta, submitted: Option<usize>) -> bool {
        present(&meta.request_id)
            && matches!(meta.mode.as_deref(), None | Some("test"))
            && Some(self.summary.total) == submitted
            && self.results.iter().all(|row| batch_item(row, false))
    }
}

impl Evidence<RequestMeta> for Submission {
    fn valid(&self, meta: &RequestMeta, _: Option<usize>) -> bool {
        present(&meta.request_id)
            && valid_id(&self.request_id)
            && self.status == "pending"
            && present(&self.vat_number)
    }
}

impl Evidence<RequestMeta> for BatchSubmission {
    fn valid(&self, meta: &RequestMeta, submitted: Option<usize>) -> bool {
        present(&meta.request_id)
            && Some(self.total) == submitted
            && self
                .rejected
                .iter()
                .all(|row| item_error(&row.error, &row.vat_number))
            && match &self.batch_id {
                Some(id) => self.status == "pending" && valid_id(id),
                None => self.status == "completed",
            }
    }
}

fn table(rates: &VatRates) -> bool {
    country(&rates.country_code)
        && present(&rates.country_name)
        && rates.currency.len() == 3
        && rates.currency.bytes().all(|b| b.is_ascii_alphabetic())
}

impl Evidence<RatesMeta> for Vec<VatRates> {
    fn valid(&self, meta: &RatesMeta, _: Option<usize>) -> bool {
        present(&meta.request_id) && meta.count == self.len() as u64 && self.iter().all(table)
    }
}

impl Evidence<RequestMeta> for VatRates {
    fn valid(&self, meta: &RequestMeta, _: Option<usize>) -> bool {
        present(&meta.request_id) && table(self)
    }
}

fn endpoint(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?']).next().unwrap_or_default();
    present(host)
        && !host.contains('@')
        && !url.contains(['#', '\\'])
        && !url.contains(char::is_whitespace)
        && !url.contains(char::is_control)
}

impl Evidence<RequestMeta> for WebhookConfig {
    fn valid(&self, meta: &RequestMeta, _: Option<usize>) -> bool {
        present(&meta.request_id) && endpoint(&self.url) && present(&self.signing_secret)
    }
}

impl Evidence<RequestMeta> for DeletedWebhook {
    fn valid(&self, meta: &RequestMeta, _: Option<usize>) -> bool {
        present(&meta.request_id) && self.deleted
    }
}

fn outcome(status: Option<u16>, success: bool) -> bool {
    match status {
        Some(code) => (100..600).contains(&code) && success == (200..300).contains(&code),
        None => !success,
    }
}

impl Evidence<RequestMeta> for WebhookAttempt {
    fn valid(&self, meta: &RequestMeta, _: Option<usize>) -> bool {
        present(&meta.request_id) && outcome(self.status_code, self.success)
    }
}

fn delivery(row: &DeliverySummary) -> bool {
    valid_id(&row.id)
        && present(&row.event_type)
        && endpoint(&row.url)
        && row.attempt_number > 0
        && outcome(row.response_status, row.success)
}

impl Evidence<RequestMeta> for DeliveryPage {
    fn valid(&self, meta: &RequestMeta, _: Option<usize>) -> bool {
        present(&meta.request_id)
            && (!self.has_more || !self.deliveries.is_empty())
            && self.deliveries.iter().all(delivery)
    }
}

impl Evidence<RequestMeta> for WebhookDelivery {
    fn valid(&self, meta: &RequestMeta, _: Option<usize>) -> bool {
        present(&meta.request_id) && delivery(&self.summary)
    }
}
