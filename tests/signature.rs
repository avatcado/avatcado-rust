use avatcado::{BatchItem, ErrorKind, WebhookEvent, WebhookVerifier};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::collections::BTreeMap;
use std::time::{Duration, UNIX_EPOCH};

const SECRET: &str = "local-signature-fixture";
const CLOCK: u64 = 1768478400;
const BODY: &str = " { \"event\":\"test\", \"data\":{\"message\":\"café\",\"future\":1}, \"created_at\":\"2026-01-15T12:00:00Z\" }\n";

fn signed(body: &[u8], time: u64) -> BTreeMap<String, String> {
    let timestamp = time.to_string();
    let mut mac = Hmac::<Sha256>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(format!("{timestamp}.").as_bytes());
    mac.update(body);
    let digest = mac.finalize().into_bytes();
    let mut value = String::from("sha256=");
    use std::fmt::Write;
    for byte in digest {
        write!(value, "{byte:02x}").unwrap();
    }
    BTreeMap::from([
        ("X-Avatcado-Timestamp".into(), timestamp),
        ("X-Avatcado-Signature".into(), value),
    ])
}

#[test]
fn raw_bytes_and_both_header_families() {
    let verifier = WebhookVerifier::new(SECRET).unwrap();
    let body = BODY.as_bytes();
    let now = UNIX_EPOCH + Duration::from_secs(CLOCK);
    for time in [CLOCK - 300, CLOCK, CLOCK + 300] {
        let headers = signed(body, time);
        let legacy: BTreeMap<_, _> = headers
            .iter()
            .map(|(k, v)| (k.replace("Avatcado", "Vatly"), v.clone()))
            .collect();
        for input in [&headers, &legacy] {
            let event = verifier.verify_at(body, input, now).unwrap();
            assert!(event.job_id().is_none());
            assert!(matches!(event,WebhookEvent::Test{data,..} if data.message=="café"));
        }
    }
}

#[test]
fn invalid_callbacks_are_rejected_without_leaking_input() {
    let verifier = WebhookVerifier::new(SECRET).unwrap();
    let body = BODY.as_bytes();
    let now = UNIX_EPOCH + Duration::from_secs(CLOCK);
    let headers = signed(body, CLOCK);
    let mut duplicate = headers.clone();
    duplicate.insert("x-avatcado-signature".into(), "bad".into());
    let mut partial = headers.clone();
    partial.remove("X-Avatcado-Timestamp");
    let mut bad = headers.clone();
    bad.insert("X-Avatcado-Timestamp".into(), "bad time".into());
    for input in [
        BTreeMap::new(),
        duplicate,
        partial,
        bad,
        signed(body, CLOCK + 301),
        signed(body, CLOCK - 301),
    ] {
        let error = verifier.verify_at(body, &input, now).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidWebhook);
        assert!(!format!("{error} {error:?} {verifier:?}").contains(SECRET));
    }
    assert!(
        verifier
            .verify_at(&body[..body.len() - 1], &headers, now)
            .is_err()
    );
    assert!(
        WebhookVerifier::new("other")
            .unwrap()
            .verify_at(body, &headers, now)
            .is_err()
    );
    assert!(verifier.verify_at(b"{", signed(b"{", CLOCK), now).is_err());
    assert!(verifier.tolerance(Duration::from_secs(301)).is_err());
}

#[test]
fn historical_batch_metadata_and_future_events() {
    let verifier = WebhookVerifier::new(SECRET).unwrap();
    let now = UNIX_EPOCH + Duration::from_secs(CLOCK);
    let future=br#"{"event":"future","created_at":"2026-01-15T12:00:00Z","data":{"reference":"sensitive"}}"#;
    let event = verifier
        .verify_at(future, signed(future, CLOCK), now)
        .unwrap();
    assert!(matches!(event, WebhookEvent::Unknown(_)));
    assert!(!format!("{event:?}").contains("sensitive"));
    let saved=br#"{"event":"batch.completed","created_at":"2026-01-15T12:00:00Z","data":{"batch_id":"00000000-0000-4000-8000-000000000001",
        "results":[{"data":{"valid":true,"vat_number":"DE111111111","country_code":"DE",
        "company":null,"requested_at":"2026-01-15T12:00:00Z"},"meta":{}}],
        "summary":{"total":1,"succeeded":1,"failed":0}}}"#;
    let event = verifier
        .verify_at(saved, signed(saved, CLOCK), now)
        .unwrap();
    assert_eq!(event.job_id(), Some("00000000-0000-4000-8000-000000000001"));
    let WebhookEvent::BatchCompleted { data, .. } = event else {
        panic!("expected batch")
    };
    let BatchItem::Checked { meta, .. } = &data.results[0] else {
        panic!("expected success")
    };
    assert!(meta.source_status.is_none() && meta.cached.is_none());
}

#[test]
fn signed_callbacks_require_usable_evidence() {
    let verifier = WebhookVerifier::new(SECRET).unwrap();
    let now = UNIX_EPOCH + Duration::from_secs(CLOCK);
    for body in [
        r#"{"event":"test","data":{"message":" "},"created_at":"2026-01-15T12:00:00Z"}"#,
        r#"{"event":"validation.failed","data":{"vat_number":"DE000000000"},"error":{"code":"invalid_input","message":"rejected"},"meta":{"request_id":"bad"},"created_at":"2026-01-15T12:00:00Z"}"#,
        r#"{"event":"validation.failed","data":{"vat_number":"DE000000000"},"error":{"code":"invalid_input","message":"rejected","vat_number":"AT000000000"},"meta":{"request_id":"00000000-0000-4000-8000-000000000001"},"created_at":"2026-01-15T12:00:00Z"}"#,
        r#"{"event":"batch.completed","data":{"batch_id":"","results":[],"summary":{"total":0,"succeeded":0,"failed":0}},"created_at":"2026-01-15T12:00:00Z"}"#,
        r#"{"event":"test","created_at":"2026-01-15T12:00:00Z","data":{"message":"first","message":"last"}}"#,
        r#"{"event":"test","created_at":"2026-01-15T12:00:00Z","data":{"message":"ok"},"error":{"code":"upstream_unavailable","message":"retry"}}"#,
    ] {
        let wire = body.as_bytes();
        let error = verifier
            .verify_at(wire, signed(wire, CLOCK), now)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidWebhook);
    }
}
