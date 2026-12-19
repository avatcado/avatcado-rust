use crate::{
    Client, Request,
    models::{millis, nullable},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use time::OffsetDateTime;

use crate::{Company, SourceStatus};

/// HTTP trace for async jobs, rate details and webhook controls.
#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RequestMeta {
    pub request_id: String,
}
redacted!(RequestMeta);

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct EoriValidation {
    pub valid: bool,
    pub eori_number: String,
    pub country_code: String,
    #[serde(deserialize_with = "nullable")]
    pub company: Option<Company>,
    #[serde(with = "time::serde::rfc3339")]
    pub requested_at: OffsetDateTime,
}
redacted!(EoriValidation);

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct EoriMeta {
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(rename = "request_duration_ms", with = "millis")]
    pub request_duration: Duration,
}
redacted!(EoriMeta);

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OtherRate {
    pub rate: serde_json::Number,
    pub r#type: String,
}
redacted!(OtherRate);

/// Rates are percentages. For example, 21 means 21 percent.
#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct VatRates {
    pub country_code: String,
    pub country_name: String,
    pub currency: String,
    pub standard_rate: serde_json::Number,
    pub other_rates: Vec<OtherRate>,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}
redacted!(VatRates);

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RatesMeta {
    pub request_id: String,
    pub count: u64,
}
redacted!(RatesMeta);

#[derive(Debug)]
pub struct Eori<'a>(&'a Client);
#[derive(Debug)]
pub struct Rates<'a>(&'a Client);
#[derive(Debug)]
pub struct EoriOptions(());

impl Client {
    /// Access EORI validation. Only the cache preference is configurable here.
    pub fn eori(&self) -> Eori<'_> {
        Eori(self)
    }
    /// Look up VAT rates by country or as a complete list.
    pub fn rates(&self) -> Rates<'_> {
        Rates(self)
    }
}

impl Eori<'_> {
    /// Validate an EORI number and retain its independent source metadata.
    pub fn validate(
        &self,
        number: impl Into<String>,
    ) -> Request<EoriValidation, EoriMeta, EoriOptions> {
        self.0
            .request("validateEoriNumber", "GET", "/v1/eori/validate")
            .arg("eori_number", number.into())
    }
}

impl Request<EoriValidation, EoriMeta, EoriOptions> {
    /// Set the cache preference explicitly. Omit for the server default.
    pub fn cache(self, value: bool) -> Self {
        self.arg("cache", value)
    }
}

impl Rates<'_> {
    /// List rate tables and the total country count.
    pub fn list(&self) -> Request<Vec<VatRates>, RatesMeta> {
        self.0.request("listVatRates", "GET", "/v1/rates")
    }

    /// Get one rate table for a two-letter country code.
    pub fn get(&self, country: impl AsRef<str>) -> Request<VatRates, RequestMeta> {
        let code = country.as_ref();
        let mut call = self.0.request(
            "getVatRateByCountry",
            "GET",
            format!("/v1/rates/{}", code.to_ascii_uppercase()),
        );
        call.invalid = code.len() != 2 || !code.bytes().all(|b| b.is_ascii_alphabetic());
        call
    }
}
