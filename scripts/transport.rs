//! Check actual socket cancellation and redirect handling against a disposable loopback peer.
use avatcado::{Client, ErrorKind};
use std::time::Duration;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let url = std::env::var("AVATCADO_BASE_URL").unwrap();
    assert!(url.starts_with("http://127.0.0.1:"));
    let api = Client::builder("avat_test_sdk_fixture")
        .base_url(url)
        .max_retries(1)
        .build()
        .unwrap();
    let pending = tokio::spawn(
        api.vat()
            .validate("DE111111111")
            .request_id("cancel")
            .send(),
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    pending.abort();
    assert!(pending.await.unwrap_err().is_cancelled());
    let failure = api
        .vat()
        .validate("DE111111111")
        .request_id("redirect")
        .send()
        .await
        .unwrap_err();
    assert_eq!(failure.kind(), ErrorKind::InvalidResponse);
    for (trace, kind) in [
        ("truncated", ErrorKind::Unauthorized),
        ("repeated", ErrorKind::RateLimited),
        ("oversize", ErrorKind::InvalidResponse),
    ] {
        let error = api
            .vat()
            .validate("DE111111111")
            .request_id(trace)
            .send()
            .await
            .unwrap_err();
        assert_eq!(error.kind(), kind);
        assert!(!error.retryable());
        if trace == "truncated" {
            assert_eq!(error.status(), Some(401));
            assert!(error.info().is_none());
        }
    }
    println!("Rust transport checks passed");
}
