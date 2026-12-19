//! Also compiled as a standalone consumer against the packaged crate.

use avatcado::{Client, DeliveryStatus, ErrorKind, RateLimit, Response, WebhookVerifier};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::{Duration, UNIX_EPOCH};

pub fn headers(source: &Value) -> BTreeMap<String, String> {
    serde_json::from_value(source["headers"].clone()).unwrap()
}

fn equal(expected: &Value, value: &Value) -> bool {
    match (expected, value) {
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|x| equal(v, x)))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| equal(x, y))
        }
        (Value::String(a), Value::String(b)) if a.ends_with(".000Z") => {
            a == b || a.replace(".000Z", "Z") == *b
        }
        _ => expected == value,
    }
}

fn compare_limit(limits: &RateLimit, response: &Value) {
    let h = headers(response);
    assert_eq!(
        limits.limit,
        h.get("x-ratelimit-limit").map(|v| v.parse().unwrap())
    );
    assert_eq!(
        limits.remaining,
        h.get("x-ratelimit-remaining").map(|v| v.parse().unwrap())
    );
    assert_eq!(
        limits.burst_limit,
        h.get("x-burst-limit").map(|v| v.parse().unwrap())
    );
    assert_eq!(
        limits.burst_remaining,
        h.get("x-burst-remaining").map(|v| v.parse().unwrap())
    );
    assert_eq!(
        limits.retry_after,
        h.get("retry-after")
            .map(|v| Duration::from_secs(v.parse().unwrap()))
    );
    assert_eq!(
        limits.reset,
        h.get("x-ratelimit-reset")
            .map(|v| time::OffsetDateTime::parse(
                v,
                &time::format_description::well_known::Rfc3339
            )
            .unwrap())
    );
}

fn compare<T: Serialize, M: Serialize>(response: &Value, result: avatcado::Result<Response<T, M>>) {
    let status = response["status"].as_u64().unwrap() as u16;
    let body = &response["body"];
    match result {
        Ok(value) => {
            assert_eq!(status, value.status);
            assert!(
                equal(&body["data"], &serde_json::to_value(value.data).unwrap()),
                "data did not round trip"
            );
            assert!(
                equal(&body["meta"], &serde_json::to_value(value.meta).unwrap()),
                "metadata did not round trip"
            );
            compare_limit(&value.rate_limit, response);
        }
        Err(err) => {
            assert_eq!(err.status(), Some(status));
            let expected = match status {
                400 | 422 => ErrorKind::InvalidInput,
                401 => ErrorKind::Unauthorized,
                403 => ErrorKind::Forbidden,
                404 => ErrorKind::NotFound,
                429 => ErrorKind::RateLimited,
                500..=599 => ErrorKind::Unavailable,
                _ => panic!("Unrecognized rejection status"),
            };
            assert_eq!(err.kind(), expected);
            assert!(err.code() == body["error"]["code"]);
            assert!(err.request_id() == body["meta"]["request_id"].as_str());
            assert!(err.validation_id() == body["meta"]["validation_id"].as_str());
            assert!(
                equal(
                    &body["error"],
                    &serde_json::to_value(err.info().unwrap()).unwrap()
                ),
                "error did not round trip"
            );
            compare_limit(err.rate_limit(), response);
        }
    }
}

pub async fn exercise(api: &Client, sample: &Value) {
    let request = &sample["request"];
    let path = request["path"].as_str().unwrap();
    let trace = request["headers"]["x-request-id"].as_str().unwrap();
    let parts: Vec<_> = path.split('/').collect();
    let mut args = request["body"].as_object().cloned().unwrap_or_default();
    if let Some((_, query)) = path.split_once('?') {
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').unwrap();
            let item = match key {
                "cache" | "fallback" => Value::Bool(value.parse().unwrap()),
                "limit" => Value::from(value.parse::<u8>().unwrap()),
                _ => Value::from(value),
            };
            args.insert(key.into(), item);
        }
    }
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    let flag = |key: &str| args.get(key).and_then(Value::as_bool);
    let numbers = || {
        args["vat_numbers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_str().unwrap())
    };
    let response = &sample["response"];
    macro_rules! run {
        ($request:expr) => {
            compare(response, $request.request_id(trace).send().await)
        };
    }
    macro_rules! vat {
        ($request:expr) => {{
            let mut call = $request;
            if let Some(id) = text("requester_vat_number") {
                call = call.requester_vat_number(id);
            }
            if let Some(value) = flag("cache") {
                call = call.cache(value);
            }
            if let Some(value) = flag("fallback") {
                call = call.fallback(value);
            }
            run!(call)
        }};
    }
    match sample["operation"].as_str().unwrap() {
        "validateVatNumber" => vat!(api.vat().validate(text("vat_number").unwrap())),
        "batchValidateVatNumbers" => vat!(api.vat().validate_batch(numbers())),
        "asyncValidateVatNumber" => vat!(api.vat().submit(text("vat_number").unwrap())),
        "asyncBatchValidateVatNumbers" => vat!(api.vat().submit_batch(numbers())),
        "validateEoriNumber" => {
            let mut call = api.eori().validate(text("eori_number").unwrap());
            if let Some(cache) = flag("cache") {
                call = call.cache(cache);
            }
            run!(call)
        }
        "listVatRates" => run!(api.rates().list()),
        "getVatRateByCountry" => run!(api.rates().get(parts[3])),
        "getWebhookConfig" => run!(api.webhooks().get_config()),
        "putWebhookConfig" => {
            let mut call = api.webhooks().put_config(text("url").unwrap());
            if let Some(enabled) = flag("enabled") {
                call = call.enabled(enabled);
            }
            run!(call)
        }
        "deleteWebhookConfig" => run!(api.webhooks().delete_config()),
        "testWebhook" => run!(api.webhooks().test()),
        "listWebhookDeliveries" => {
            let mut call = api.webhooks().list_deliveries();
            if let Some(limit) = args.get("limit").and_then(Value::as_u64) {
                call = call.limit(limit as u8);
            }
            if let Some(cursor) = text("cursor") {
                call = call.cursor(cursor);
            }
            match text("status") {
                Some("success") => call = call.status(DeliveryStatus::Success),
                Some("failed") => call = call.status(DeliveryStatus::Failed),
                _ => {}
            }
            run!(call)
        }
        "getWebhookDelivery" => run!(api.webhooks().get_delivery(parts[4])),
        "replayWebhookDelivery" => run!(api.webhooks().replay(parts[4])),
        _ => panic!("Unrecognized operation"),
    }
}

pub fn verify_callback(item: &Value, secret: &str) {
    let headers = headers(item);
    let body = item["body"].as_str().unwrap().as_bytes();
    let now = UNIX_EPOCH + Duration::from_secs(headers["x-avatcado-timestamp"].parse().unwrap());
    let verifier = WebhookVerifier::new(secret).unwrap();
    let event = verifier.verify_at(body, &headers, now).unwrap();
    assert!(equal(
        &serde_json::from_slice(body).unwrap(),
        &serde_json::to_value(event).unwrap()
    ));
    let mut altered = body.to_vec();
    altered.push(b' ');
    assert_eq!(
        verifier
            .verify_at(&altered, &headers, now)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidWebhook
    );
    assert_eq!(
        verifier
            .verify_at(body, &headers, now + Duration::from_secs(301))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidWebhook
    );
}
