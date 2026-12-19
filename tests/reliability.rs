use avatcado::{
    Client, ErrorKind, HttpRequest, HttpResponse, TransportError, testing::MockTransport,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

const KEY: &str = "avat_test_sdk_fixture";
const NUMBER: &str = "DE111111111";
fn burst() -> HttpResponse {
    MockTransport::failure(429, "burst_limit_exceeded")
        .header("Retry-After", "1")
        .header("X-Burst-Limit", "20")
        .header("X-Burst-Remaining", "0")
}

struct Signal(Option<tokio::sync::oneshot::Sender<()>>);
impl Drop for Signal {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
    }
}

#[tokio::test]
async fn dropping_a_call_drops_the_active_exchange() {
    let (observed, started) = tokio::sync::oneshot::channel();
    let (done, stopped) = tokio::sync::oneshot::channel();
    let senders = Mutex::new(Some((observed, done)));
    let client = Client::builder(KEY)
        .transport(move |_: HttpRequest| {
            let (observed, done) = senders.lock().unwrap().take().unwrap();
            async move {
                let _guard = Signal(Some(done));
                observed.send(()).unwrap();
                std::future::pending().await
            }
        })
        .build()
        .unwrap();
    let task = tokio::spawn(client.vat().validate(NUMBER).send());
    started.await.unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(1), stopped)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn dropping_the_future_during_retry_after_stops_a_second_dispatch() {
    let mock = MockTransport::new([burst()]);
    let (sent, mut observed) = tokio::sync::mpsc::unbounded_channel();
    let client = Client::builder(KEY)
        .transport(mock.clone())
        .max_retries(2)
        .on_attempt(move |event| sent.send(event.clone()).unwrap())
        .build()
        .unwrap();
    let task = tokio::spawn(client.vat().validate(NUMBER).send());
    let attempt = observed.recv().await.unwrap();
    assert!(attempt.will_retry);
    assert!(!format!("{attempt:?}").contains(NUMBER));
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    tokio::time::advance(Duration::from_secs(2)).await;
    mock.assert_satisfied();
}

#[tokio::test(start_paused = true)]
async fn overall_deadline_includes_transport_and_backoff() {
    let mock = MockTransport::new([burst()]);
    let client = Client::builder(KEY)
        .transport(mock.clone())
        .max_retries(2)
        .total_timeout(Duration::from_millis(100))
        .build()
        .unwrap();
    let denied = client.vat().validate(NUMBER).send().await.unwrap_err();
    assert_eq!(denied.kind(), ErrorKind::RateLimited);
    assert_eq!(
        denied.rate_limit().retry_after,
        Some(Duration::from_secs(1))
    );
    assert_eq!(denied.rate_limit().burst_limit, Some(20));
    assert_eq!(denied.rate_limit().burst_remaining, Some(0));
    mock.assert_satisfied();

    let slow = Client::builder(KEY)
        .transport(|_: HttpRequest| std::future::pending())
        .timeout(Duration::from_secs(2))
        .total_timeout(Duration::from_millis(120))
        .build()
        .unwrap();
    let start = tokio::time::Instant::now();
    let failure = slow.vat().validate(NUMBER).send().await.unwrap_err();
    assert_eq!(failure.kind(), ErrorKind::Timeout);
    assert!(failure.request_id().is_some());
    assert_eq!(start.elapsed(), Duration::from_millis(120));
}

#[tokio::test(start_paused = true)]
async fn eligible_retries_keep_the_same_trace() {
    let mock = MockTransport::new([
        MockTransport::failure(503, "upstream_unavailable"),
        MockTransport::vat("DE000000000", false),
    ]);
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let recorded = attempts.clone();
    let client = Client::builder(KEY)
        .transport(mock.clone())
        .max_retries(1)
        .on_attempt(move |a| recorded.lock().unwrap().push(a.clone()))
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
    let events = attempts.lock().unwrap();
    assert_eq!(
        events
            .iter()
            .map(|a| a.request_id.as_str())
            .collect::<Vec<_>>(),
        ["trace", "trace"]
    );
    assert_eq!(events.iter().map(|a| a.number).collect::<Vec<_>>(), [1, 2]);
    assert!(events[0].will_retry && !events[1].will_retry);
    mock.assert_satisfied();
}

#[tokio::test(start_paused = true)]
async fn structured_burst_refusal_can_retry_a_write() {
    let body = r#"{"data":{"request_id":"00000000-0000-4000-8000-000000000001","vat_number":"DE111111111","status":"pending"},"meta":{"request_id":"trace"}}"#;
    let fake = MockTransport::new([burst(), HttpResponse::new(202, body)]);
    let client = Client::builder(KEY)
        .max_retries(1)
        .transport(fake.clone())
        .build()
        .unwrap();
    let result = client.vat().submit(NUMBER).send().await.unwrap();
    assert_eq!(
        result.data.request_id,
        "00000000-0000-4000-8000-000000000001"
    );
    assert_eq!(result.meta.request_id, "trace");
    fake.assert_satisfied();
}

#[tokio::test]
async fn no_retries_after_uncertain_writes() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let calls = attempts.clone();
    let api = Client::builder(KEY)
        .max_retries(3)
        .transport(move |_: HttpRequest| {
            calls.fetch_add(1, Ordering::Relaxed);
            async { Err(TransportError::Network) }
        })
        .build()
        .unwrap();
    let errors = [
        api.vat().submit(NUMBER).send().await.unwrap_err(),
        api.vat().submit_batch([NUMBER]).send().await.unwrap_err(),
        api.webhooks().test().send().await.unwrap_err(),
        api.webhooks()
            .replay("00000000-0000-4000-8000-000000000001")
            .send()
            .await
            .unwrap_err(),
    ];
    assert_eq!(attempts.load(Ordering::Relaxed), errors.len());
    for e in errors {
        assert_eq!(e.kind(), ErrorKind::Network);
        assert!(!e.retryable());
    }
}

#[tokio::test]
async fn mock_is_isolated_and_thread_safe() {
    let yes = MockTransport::new((0..40).map(|_| MockTransport::vat(NUMBER, true)));
    let no = MockTransport::new((0..40).map(|_| MockTransport::vat("DE000000000", false)));
    let first = Client::builder(KEY).transport(yes.clone()).build().unwrap();
    let second = Client::builder(KEY).transport(no.clone()).build().unwrap();
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..40 {
        let positive = first.vat().validate(NUMBER);
        let negative = second.vat().validate("DE000000000");
        tasks.spawn(async move {
            assert!(positive.send().await.unwrap().data.valid);
            assert!(!negative.send().await.unwrap().data.valid);
        });
    }
    while let Some(task) = tasks.join_next().await {
        task.unwrap();
    }
    yes.assert_satisfied();
    no.assert_satisfied();
    assert_eq!(no.call_count(), 40);
    assert!(second.vat().validate(NUMBER).send().await.is_err());
    assert!(!no.is_satisfied());
    assert!(!format!("{yes:?} {first:?}").contains(KEY));
}

#[tokio::test]
async fn malformed_responses_are_never_negative_answers() {
    let valid = String::from_utf8(MockTransport::vat(NUMBER, false).body).unwrap();
    for raw in [
        "bad JSON".into(),
        "{}".into(),
        valid.replace("false", "\"false\""),
        valid.replace("\"company\":null,", ""),
        valid.replace("2026-01-15T12:00:00.000Z", "bad date"),
    ] {
        let fake = MockTransport::new([HttpResponse::new(200, raw)]);
        let api = Client::builder(KEY).transport(fake).build().unwrap();
        let err = api
            .vat()
            .validate(NUMBER)
            .request_id("trace")
            .send()
            .await
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidResponse);
        assert_eq!(err.request_id(), Some("trace"));
    }
}

#[tokio::test]
async fn invalid_destinations_and_parameters_stop_before_dispatch() {
    let mock = MockTransport::new([]);
    for origin in [
        "https://example.test",
        "http://api.avatcado.com",
        "http://127.0.0.1:0",
        "http://127.0.0.1:80/path",
    ] {
        assert!(
            Client::builder(KEY)
                .base_url(origin)
                .transport(mock.clone())
                .build()
                .is_err()
        );
    }
    let api = Client::builder(KEY)
        .transport(mock.clone())
        .build()
        .unwrap();
    assert!(api.rates().get("NL/..").send().await.is_err());
    assert!(
        api.rates()
            .list()
            .request_id("bad\nheader")
            .send()
            .await
            .is_err()
    );
    assert!(api.webhooks().get_delivery("bad-id").send().await.is_err());
    for (count, minimum) in [(0, 0), (1_500, 1_001)] {
        let mut numbers = std::iter::repeat_n(NUMBER, count);
        assert_eq!(
            api.vat()
                .submit_batch(&mut numbers)
                .send()
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidArgument,
        );
        assert_eq!(numbers.len(), count - minimum);
    }
    assert!(
        api.webhooks()
            .list_deliveries()
            .limit(51)
            .send()
            .await
            .is_err()
    );
    mock.assert_satisfied();
}

#[tokio::test]
async fn options_remain_absent_or_explicit_on_every_vat_method() {
    for cache in [None, Some(true), Some(false)] {
        for fallback in [None, Some(true), Some(false)] {
            let client = Client::builder(KEY)
                .transport(move |request: HttpRequest| async move {
                    if let Some(raw) = request.body {
                        let obj: serde_json::Value = serde_json::from_slice(&raw).unwrap();
                        assert_eq!(obj.get("cache").map(|v| v.as_bool().unwrap()), cache);
                        assert_eq!(obj.get("fallback").map(|v| v.as_bool().unwrap()), fallback);
                        assert_eq!(obj["requester_vat_number"], "NL111111111B01");
                    } else {
                        let mut expected = concat!(
                            "https://api.avatcado.com/v1/validate?vat_number=DE%20%2B%26%3D",
                            "&requester_vat_number=NL111111111B01",
                        )
                        .to_string();
                        if let Some(flag) = cache {
                            expected.push_str(&format!("&cache={flag}"));
                        }
                        if let Some(flag) = fallback {
                            expected.push_str(&format!("&fallback={flag}"));
                        }
                        assert_eq!(request.url, expected);
                    }
                    Ok(burst())
                })
                .build()
                .unwrap();
            macro_rules! invoke {
                ($request:expr) => {{
                    let mut call = $request.requester_vat_number("NL111111111B01");
                    if let Some(flag) = cache {
                        call = call.cache(flag);
                    }
                    if let Some(flag) = fallback {
                        call = call.fallback(flag);
                    }
                    assert_eq!(
                        call.send().await.unwrap_err().kind(),
                        ErrorKind::RateLimited
                    );
                }};
            }
            invoke!(client.vat().validate("DE +&="));
            invoke!(client.vat().submit(NUMBER));
            invoke!(client.vat().validate_batch([NUMBER]));
            invoke!(client.vat().submit_batch([NUMBER]));
        }
    }
}

#[cfg(not(feature = "http"))]
#[test]
fn no_default_features_requires_a_transport() {
    assert_eq!(
        Client::new(KEY).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
}
