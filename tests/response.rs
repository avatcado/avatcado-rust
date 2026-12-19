use avatcado::{Client, ErrorKind, HttpResponse, testing::MockTransport};
use serde_json::{Value, json};
use std::fmt::Debug;

const KEY: &str = "avat_test_sdk_fixture";
const NUMBER: &str = "DE000000000";
const JOB: &str = "00000000-0000-4000-8000-000000000001";

fn response(body: Value, status: u16) -> Client {
    Client::builder(KEY)
        .transport(MockTransport::new([HttpResponse::new(
            status,
            body.to_string(),
        )]))
        .build()
        .unwrap()
}

fn reply(data: Value) -> Client {
    response(
        json!({"data":data,"meta":{"request_id":"trace","request_duration_ms":2}}),
        200,
    )
}

fn negative() -> Value {
    serde_json::from_slice(&MockTransport::vat(NUMBER, false).body).unwrap()
}

fn malformed<T: Debug>(outcome: avatcado::Result<T>, status: u16) {
    let issue = outcome.unwrap_err();
    assert_eq!(issue.kind(), ErrorKind::InvalidResponse);
    assert_eq!(issue.status(), Some(status));
    assert!(!issue.retryable());
}

#[tokio::test(start_paused = true)]
async fn malformed_burst_refusals_never_repeat_submissions() {
    let denial = json!({"error":{"code":"burst_limit_exceeded","message":"wait"},"meta":{"request_id":"trace"}});
    for (field, value) in [
        ("/error/message", json!(" ")),
        ("/meta/request_id", json!("")),
    ] {
        let mut invalid = denial.clone();
        *invalid.pointer_mut(field).unwrap() = value;
        terminal_write(HttpResponse::new(429, invalid.to_string())).await;
    }
    for key in ["data", "Data", "ERROR"] {
        let mut invalid = denial.clone();
        invalid[key] = Value::Null;
        terminal_write(HttpResponse::new(429, invalid.to_string())).await;
    }
}

async fn terminal_write(wire: HttpResponse) {
    let mock = MockTransport::new([wire]);
    let sdk = Client::builder(KEY)
        .max_retries(1)
        .transport(mock.clone())
        .build()
        .unwrap();
    let issue = sdk.vat().submit(NUMBER).send().await.unwrap_err();
    assert_eq!(issue.kind(), ErrorKind::RateLimited);
    assert!(!issue.retryable());
    mock.assert_satisfied();
}

#[tokio::test(start_paused = true)]
async fn ambiguous_retry_after_never_repeats_a_request() {
    for invalid in ["bogus", "0, 3600", "+0", "-0", ""] {
        terminal_write(
            MockTransport::failure(429, "burst_limit_exceeded").header("Retry-After", invalid),
        )
        .await;
        let mock = MockTransport::new([
            MockTransport::failure(503, "upstream_unavailable").header("Retry-After", invalid)
        ]);
        let sdk = Client::builder(KEY)
            .max_retries(1)
            .transport(mock.clone())
            .build()
            .unwrap();
        let issue = sdk.rates().list().send().await.unwrap_err();
        assert_eq!(issue.status(), Some(503));
        assert!(!issue.retryable());
        mock.assert_satisfied();
    }
    terminal_write(
        MockTransport::failure(429, "burst_limit_exceeded")
            .header("Retry-After", "3600")
            .header("retry-after", "0"),
    )
    .await;
}

#[tokio::test]
async fn api_links_and_codes_are_safe_to_expose() {
    for code in ["avat_private_material", "contains spaces", "UPPERCASE"] {
        let failure = response(
            json!({"error":{"code":code,"message":"private"},"meta":{"request_id":"trace"}}),
            401,
        )
        .vat()
        .validate(NUMBER)
        .send()
        .await
        .unwrap_err();
        assert_eq!(failure.kind(), ErrorKind::Unauthorized);
        assert_eq!(failure.code(), "unknown_error");
        assert!(!format!("{failure:?}").contains(code));
    }
    let docs = "https://docs.avatcado.com/errors/tier_insufficient";
    for (documentation, billing, expected) in [
        (docs, "https://www.avatcado.com/dashboard/billing", true),
        (docs, "https://avatcado.com/dashboard/billing", true),
        (
            "https://docs.avatcado.com/errors/other",
            "https://avatcado.com@invalid.example/dashboard/billing",
            false,
        ),
    ] {
        let body = json!({"error":{"code":"tier_insufficient","message":"private","docs_url":documentation,"upgrade_url":billing},"meta":{"request_id":"trace"}});
        let failure = response(body, 403)
            .webhooks()
            .get_config()
            .send()
            .await
            .unwrap_err();
        let info = failure.info().unwrap();
        assert_eq!(info.docs_url.as_deref(), expected.then_some(documentation));
        assert_eq!(info.upgrade_url.as_deref(), expected.then_some(billing));
    }
}

#[tokio::test]
async fn contradictory_provenance_never_confirms_registration() {
    for (field, value) in [
        ("source", json!("  ")),
        ("cached", json!(true)),
        ("stale", json!(true)),
        ("source_status", json!("cached")),
        ("mode", json!("other")),
        ("request_id", json!("")),
    ] {
        let mut body = negative();
        body["meta"][field] = value;
        malformed(response(body, 200).vat().validate(NUMBER).send().await, 200);
    }
    let mut body = negative();
    body["meta"]["source_status"] = json!("future");
    body["new_field"] = json!({"unexpected":true});
    let result = response(body, 200)
        .vat()
        .validate(NUMBER)
        .send()
        .await
        .unwrap();
    assert!(matches!(
        result.meta.source_status,
        avatcado::SourceStatus::Unknown(_)
    ));
    let mut eori = negative();
    eori["data"]["eori_number"] = json!(NUMBER);
    eori["meta"]["source_status"] = json!("fallback");
    malformed(
        response(eori, 200).eori().validate(NUMBER).send().await,
        200,
    );
}

#[tokio::test]
async fn ambiguous_success_and_wrong_list_size_are_invalid() {
    for name in ["error", "Error", "DATA", "Meta"] {
        let mut body = negative();
        body[name] = Value::Null;
        malformed(response(body, 200).vat().validate(NUMBER).send().await, 200);
    }
    malformed(
        response(
            json!({"data":[],"meta":{"request_id":"trace","count":1}}),
            200,
        )
        .rates()
        .list()
        .send()
        .await,
        200,
    );
}

#[tokio::test]
async fn batches_must_account_for_each_input_and_report_real_job_ids() {
    let values = [NUMBER, NUMBER];
    let direct =
        reply(json!({"results":[negative()],"summary":{"total":1,"succeeded":1,"failed":0}}));
    malformed(direct.vat().validate_batch(values).send().await, 200);
    let queued = json!({"data":{"batch_id":JOB,"total":1,"accepted":1,"status":"pending","rejected":[]},"meta":{"request_id":"trace"}});
    malformed(
        response(queued.clone(), 202)
            .vat()
            .submit_batch(values)
            .send()
            .await,
        202,
    );
    for (id, status) in [("short", "pending"), (JOB, "complete")] {
        let mut response_body = queued.clone();
        response_body["data"]["batch_id"] = json!(id);
        response_body["data"]["status"] = json!(status);
        malformed(
            response(response_body, 202)
                .vat()
                .submit_batch([NUMBER])
                .send()
                .await,
            202,
        );
        let single = json!({"data":{"request_id":id,"status":status,"vat_number":NUMBER},"meta":{"request_id":"trace"}});
        malformed(response(single, 202).vat().submit(NUMBER).send().await, 202);
    }
}

#[tokio::test]
async fn verify_webhook_management_confirmations_and_cursor_evidence() {
    malformed(
        reply(json!({"deleted":false}))
            .webhooks()
            .delete_config()
            .send()
            .await,
        200,
    );
    malformed(
        reply(json!({"has_more":true,"deliveries":[]}))
            .webhooks()
            .list_deliveries()
            .send()
            .await,
        200,
    );
    malformed(
        reply(json!({"success":false,"status_code":777,"duration_ms":0}))
            .webhooks()
            .test()
            .send()
            .await,
        200,
    );
    for (url, signing) in [
        ("http://example.test/receive", "private"),
        ("https://example.test/receive", " "),
    ] {
        malformed(reply(json!({"enabled":true,"url":url,"signing_secret":signing,"created_at":"2026-01-15T12:00:00Z"})).webhooks().get_config().send().await,200);
    }
    for (id, number, status) in [("short", 1, 200), (JOB, 0, 200), (JOB, 1, 777)] {
        let row = json!({"id":id,"url":"https://example.test/receive","event_type":"test","success":true,"duration_ms":0,"response_status":status,"attempt_number":number,"created_at":"2026-01-15T12:00:00Z"});
        malformed(
            reply(json!({"deliveries":[row],"has_more":true}))
                .webhooks()
                .list_deliveries()
                .send()
                .await,
            200,
        );
    }
}
