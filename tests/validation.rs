use avatcado::{Client, ErrorKind, HttpRequest, HttpResponse, SourceStatus};
use std::time::Duration;

const KEY: &str = "avat_test_sdk_fixture";
const NEGATIVE: &str = r#"{
    "data":{"valid":false,"vat_number":"DE000000000","country_code":"DE",
            "requested_at":"2026-01-15T12:00:00.000Z","company":null,"future":true},
    "meta":{"request_id":"trace","mode":"test","source":"test","source_status":"live",
            "cached":false,"stale":false,"request_duration_ms":2}}"#;

#[tokio::test]
async fn negative_is_a_completed_check() {
    let client = Client::builder(KEY)
        .transport(|request: HttpRequest| async move {
            assert_eq!(request.method, "GET");
            assert_eq!(
                request.url,
                "https://api.avatcado.com/v1/validate?vat_number=DE000000000"
            );
            assert_eq!(request.headers["authorization"], format!("Bearer {KEY}"));
            assert_eq!(request.headers["x-request-id"], "trace");
            assert!(!format!("{request:?}").contains(KEY));
            Ok(HttpResponse::new(200, NEGATIVE))
        })
        .build()
        .unwrap();
    let result = client
        .vat()
        .validate("DE000000000")
        .request_id("trace")
        .send()
        .await
        .unwrap();
    assert!(!result.data.valid);
    assert!(result.data.company.is_none());
    assert!(result.data.consultation_number.is_none());
    assert_eq!(result.meta.source_status, SourceStatus::Live);
    assert_eq!(result.meta.request_duration, Duration::from_millis(2));
    assert!(!format!("{result:?}").contains("DE000000000"));
}

#[tokio::test]
async fn invalid_input_and_unavailable_are_distinct() {
    for (status, code, kind) in [
        (422, "invalid_vat_format", ErrorKind::InvalidInput),
        (503, "upstream_unavailable", ErrorKind::Unavailable),
    ] {
        let api = Client::builder(KEY)
            .transport(move |_: HttpRequest| async move {
                Ok(HttpResponse::new(
                    status,
                    serde_json::json!({
                        "error":{"code":code,"message":"DE123"},"meta":{"request_id":"trace"}
                    })
                    .to_string(),
                ))
            })
            .build()
            .unwrap();
        let err = api.vat().validate("DE123").send().await.unwrap_err();
        assert_eq!(err.kind(), kind);
        assert_eq!(err.status(), Some(status));
        assert_eq!(err.code(), code);
        assert_eq!(err.request_id(), Some("trace"));
        assert!(!format!("{err:?} {err}").contains("DE123"));
    }
}
