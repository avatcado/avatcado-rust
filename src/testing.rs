//! Thread-safe, deterministic replies for server application tests.

use crate::{HttpRequest, HttpResponse, Transport, TransportError, TransportFuture};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

/// A FIFO transport that retains no HTTP requests. Clones share a single response queue.
#[derive(Clone)]
pub struct MockTransport {
    responses: Arc<[HttpResponse]>,
    calls: Arc<AtomicUsize>,
}

impl MockTransport {
    /// Return one reply per attempt. An exhausted queue yields a network error.
    pub fn new(replies: impl IntoIterator<Item = HttpResponse>) -> Self {
        Self {
            responses: replies.into_iter().collect(),
            calls: Arc::default(),
        }
    }
    /// Count all attempts, including retries and unexpected calls.
    pub fn call_count(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }
    /// Check that the number of attempts matches the supplied replies.
    pub fn is_satisfied(&self) -> bool {
        self.call_count() == self.responses.len()
    }

    /// # Panics
    /// Fails a test if there are unused replies or an unexpected attempt was made.
    pub fn assert_satisfied(&self) {
        assert_eq!(
            self.call_count(),
            self.responses.len(),
            "unexpected number of HTTP attempts"
        );
    }

    /// Make a completed check with no company or consultation number.
    pub fn vat(number: &str, valid: bool) -> HttpResponse {
        let country: String = number.chars().take(2).collect();
        let body = serde_json::json!({
            "data": {
                "valid": valid,
                "vat_number": number,
                "country_code": country,
                "company": null,
                "requested_at": "2026-01-15T12:00:00.000Z"
            },
            "meta": {
                "request_id": "offline-check",
                "request_duration_ms": 0,
                "source": "test",
                "source_status": "live",
                "cached": false,
                "stale": false,
                "mode": "test"
            }
        });
        HttpResponse::new(200, body.to_string())
    }
    /// Make an API rejection with the given HTTP status and API code.
    pub fn failure(status: u16, code: &str) -> HttpResponse {
        HttpResponse::new(
            status,
            serde_json::json!({
                "error": {"code": code, "message": "Offline test"},
                "meta": {"request_id": "offline-error"}
            })
            .to_string(),
        )
    }
}

impl Transport for MockTransport {
    fn send(&self, _: HttpRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            let index = self.calls.fetch_add(1, Ordering::Relaxed);
            self.responses
                .get(index)
                .cloned()
                .ok_or(TransportError::Network)
        })
    }
}
redacted!(MockTransport);
