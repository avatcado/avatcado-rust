mod common;

use avatcado::{Client, HttpRequest, HttpResponse};
use serde_json::Value;
use std::collections::BTreeSet;

const KEY: &str = "avat_test_sdk_fixture";
const FIXTURE: &str = include_str!("fixtures/contract-v1.json");

macro_rules! contract_cases {
    ($($name:ident => $id:literal),+ $(,)?) => {
        const IDS: &[&str] = &[$($id),+];
        $(
            #[tokio::test]
            async fn $name() {
                run_case($id).await;
            }
        )+
    };
}

contract_cases! {
    case_valid => "valid",
    case_missing_details => "missing-details",
    case_invalid => "invalid",
    case_malformed => "malformed",
    case_unavailable => "unavailable",
    case_gst => "gst",
    case_not_registered => "not-registered",
    case_requester => "requester",
    case_stale => "stale",
    case_stale_requester => "stale-requester",
    case_stale_accepted => "stale-accepted",
    case_fallback => "fallback",
    case_fallback_free => "fallback-free",
    case_fallback_requester => "fallback-requester",
    case_fallback_disabled => "fallback-disabled",
    case_fallback_accepted => "fallback-accepted",
    case_burst => "burst",
    case_quota => "quota",
    case_quota_business => "quota-business",
    case_auth => "auth",
    case_eori_eu => "eori-eu",
    case_eori_uk => "eori-uk",
    case_eori_missing_details => "eori-missing-details",
    case_eori_invalid => "eori-invalid",
    case_eori_malformed => "eori-malformed",
    case_eori_unavailable => "eori-unavailable",
    case_rates => "rates",
    case_rate => "rate",
    case_unknown_rate => "unknown-rate",
    case_batch_mixed => "batch-mixed",
    case_batch_flags => "batch-flags",
    case_batch_free => "batch-free",
    case_async_test => "async-test",
    case_async_batch_test => "async-batch-test",
    case_async_unconfigured => "async-unconfigured",
    case_hooks_free => "hooks-free",
    case_hooks_missing => "hooks-missing",
    case_hooks_disabled => "hooks-disabled",
    case_hooks_no_test => "hooks-no-test",
    case_hooks_default => "hooks-default",
    case_hooks_read => "hooks-read",
    case_hooks_test => "hooks-test",
    case_deliveries => "deliveries",
    case_deliveries_cursor => "deliveries-cursor",
    case_delivery => "delivery",
    case_delivery_other_account => "delivery-other-account",
    case_replay => "replay",
    case_async => "async",
    case_async_failed => "async-failed",
    case_async_batch => "async-batch",
    case_async_rejected => "async-rejected",
    case_hooks_delete => "hooks-delete",
    case_hooks_deleted => "hooks-deleted",
}

#[test]
fn all_operations_and_callbacks() {
    let contract: Value = serde_json::from_str(FIXTURE).unwrap();
    let samples = contract["cases"].as_array().unwrap();
    assert_eq!(contract["version"], 1);
    assert_eq!(samples.len(), 53);
    assert_eq!(
        samples
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect::<BTreeSet<_>>()
            .len(),
        53
    );
    assert_eq!(
        samples
            .iter()
            .map(|s| s["operation"].as_str().unwrap())
            .collect::<BTreeSet<_>>()
            .len(),
        14
    );
    let ids = samples
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(ids, IDS);
    assert_eq!(
        samples
            .iter()
            .filter_map(|s| s["callbacks"].as_array())
            .flatten()
            .count(),
        5
    );
}

async fn run_case(id: &str) {
    let contract: Value = serde_json::from_str(FIXTURE).unwrap();
    let sample = contract["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id)
        .unwrap();
    let expected = sample.clone();
    let client = Client::builder(KEY)
        .transport(move |request: HttpRequest| {
            let sample = expected.clone();
            async move {
                let wire = &sample["request"];
                assert_eq!(request.method, wire["method"]);
                assert_eq!(
                    request.url,
                    format!("https://api.avatcado.com{}", wire["path"].as_str().unwrap())
                );
                for (key, value) in common::headers(wire) {
                    assert_eq!(request.headers[&key], value);
                }
                assert_eq!(request.headers["authorization"], format!("Bearer {KEY}"));
                assert!(request.headers["user-agent"].starts_with("avatcado-rust/"));
                if let Some(body) = request.body {
                    assert_eq!(request.headers["content-type"], "application/json");
                    assert_eq!(
                        serde_json::from_slice::<Value>(&body).unwrap(),
                        wire["body"]
                    );
                } else {
                    assert!(wire.get("body").is_none());
                }
                let response = &sample["response"];
                let mut reply = HttpResponse::new(
                    response["status"].as_u64().unwrap() as u16,
                    response["body"].to_string(),
                );
                reply.headers = common::headers(response);
                Ok(reply)
            }
        })
        .build()
        .unwrap();
    common::exercise(&client, sample).await;
    for callback in sample["callbacks"].as_array().into_iter().flatten() {
        common::verify_callback(callback, contract["webhook_secret"].as_str().unwrap());
    }
}
