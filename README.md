# Avatcado for Rust

<img src="https://www.avatcado.com/logo-512.png" width="64" height="64" alt="" />

[![CI](https://github.com/avatcado/avatcado-rust/actions/workflows/ci.yml/badge.svg)](https://github.com/avatcado/avatcado-rust/actions/workflows/ci.yml)
![Rust 1.90](https://img.shields.io/badge/Rust-1.90%2B-126544)
[![MIT](https://img.shields.io/badge/license-MIT-126544)](https://github.com/avatcado/avatcado-rust/blob/main/LICENSE)

Validate VAT, Australian GST and EORI numbers, retrieve VAT rates, submit checks and verify signed webhooks with [Avatcado](https://www.avatcado.com). The Rust client uses async requests, typed results and serde models. Clones reuse the same HTTP connection pool.

[API guide](https://docs.avatcado.com) · [Test numbers](https://docs.avatcado.com/test-mode) · [Checkout app](https://github.com/avatcado/avatcado-rust/blob/main/examples/checkout.rs) · [Compatibility](https://github.com/avatcado/avatcado-rust/blob/main/COMPATIBILITY.md)

## Install

**0.1.0 is a release candidate.** Publication to crates.io is pending. To try it from this checkout, run `cargo run --locked --example checkout`. After release, add the crate and enable Tokio macros and a runtime in your application.

```toml
[dependencies]
avatcado = "0.1"
tokio = { version = "1", features = ["macros", "rt"] }
```

Rust 1.90 or later is required. The default `http` feature uses reqwest and rustls. Building the TLS provider can require a C toolchain. With `default-features = false`, supply your own `Transport` or a mock. Both configurations use Tokio time for request deadlines.

### Try it offline

```rust
use avatcado::{Client, testing::MockTransport};

#[tokio::main(flavor = "current_thread")]
async fn main() -> avatcado::Result<()> {
    let mock = MockTransport::new([MockTransport::vat("DE111111111", true)]);
    let client = Client::builder("avat_test_sdk_fixture")
        .transport(mock.clone())
        .build()?;
    let result = client.vat().validate("DE111111111").send().await?;
    assert!(result.data.valid);
    mock.assert_satisfied();
    Ok(())
}
```

Each mock returns queued replies in order. Its clones share the queue and call count. Make a separate mock per test. It retains no request history. `assert_satisfied()` detects missing or unexpected attempts, including retries.

### Make a test request

[Create a free account](https://www.avatcado.com/sign-up), generate an `avat_test_` key and supply it to the server through `AVATCADO_TEST_KEY`. The example sends one synthetic request when you opt in.

```sh
cargo run --locked --example checkout -- --test
```

The application reads the key explicitly. Use `Client::new(key)?` in your server code. Keep keys and webhook secrets out of client applications, source control, logs and error reports.

## Choose a response

A completed negative check is `Ok`. A malformed number and an unavailable registry are different errors.

```rust
use avatcado::{Client, ErrorKind, SourceStatus, testing::MockTransport};

async fn review(client: &Client, number: &str) -> &'static str {
    match client.vat().validate(number).send().await {
        Ok(reply) if reply.meta.stale => "Review stale answer",
        Ok(reply) if reply.meta.source_status == SourceStatus::Fallback => "Review national source",
        Ok(reply) if reply.data.valid => "Verified",
        Ok(_) => "Negative",
        Err(error) => match error.kind() {
            ErrorKind::InvalidInput => "Correct the format",
            ErrorKind::Unavailable | ErrorKind::Network
            | ErrorKind::Timeout | ErrorKind::RateLimited => "Try later",
            _ => "Check account and integration",
        },
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> avatcado::Result<()> {
    let offline = MockTransport::new([
        MockTransport::vat("DE000000000", false),
        MockTransport::failure(422, "invalid_vat_format"),
        MockTransport::failure(503, "upstream_unavailable"),
    ]);
    let client = Client::builder("avat_test_sdk_fixture")
        .transport(offline.clone())
        .build()?;
    assert_eq!(review(&client, "DE000000000").await, "Negative");
    assert_eq!(review(&client, "DE123").await, "Correct the format");
    assert_eq!(review(&client, "DE999999999").await, "Try later");
    offline.assert_satisfied();
    Ok(())
}
```

| Test value | Expected behavior |
| --- | --- |
| `DE111111111` | Completed, valid |
| `DE000000000` | Completed, negative |
| `DE123` | Invalid format |
| `DE999999999` | Registry unavailable |
| `DE666666666` and `DE777777777` | Short burst or monthly quota exceeded |

Successful results carry typed `data`, `meta`, HTTP `status` and `rate_limit`. Inspect `error.kind()` for control flow and `error.code()` for precise causes. `error.status()` is absent for local errors. `error.info()` can include untrusted text and submitted identifiers.

## Operations

Start each builder on a client and finish with `.send().await`. A request owns its arguments, so it can outlive a borrow of the client.

| Area | Methods |
| --- | --- |
| VAT and Australian GST | `vat().validate`, `validate_batch` |
| Async | `vat().submit`, `submit_batch` |
| EORI | `eori().validate` |
| VAT rates | `rates().list`, `get` |
| Webhook settings | `webhooks().get_config`, `put_config`, `delete_config`, `test` |
| Delivery history | `webhooks().list_deliveries`, `get_delivery`, `replay` |

Omit `cache` and `fallback` for server defaults. Calling `requester_vat_number` changes both defaults to off. Explicit `true` and `false` values are independent. Distinguish stale answers, national fallback, cached results and fresh VIES consultations. A consultation number is optional and appears only if returned.

A synchronous batch accepts one through fifty numbers and preserves order and duplicates. Match `BatchItem::Checked` or `BatchItem::Failed` individually. For queued jobs, store `data.request_id` or `data.batch_id` separately from the HTTP `meta.request_id`. Handle `data.rejected` immediately. An all-rejected batch has no job ID and sends no callback.

## Verify signed callbacks

Use `WebhookVerifier::new(secret)?.verify(body, headers)` with the original bytes and signature headers. Reject duplicate security headers at your HTTP boundary. Use the current server clock for production requests. The following self-contained example uses a fixed clock and a synthetic event.

```rust
use avatcado::{WebhookEvent, WebhookVerifier};
use std::time::{Duration, UNIX_EPOCH};

fn main() -> avatcado::Result<()> {
    let verifier = WebhookVerifier::new("synthetic-webhook-key-v1")?;
    let body = br#"{"event":"test","data":{"message":"Webhook configuration is working correctly."},"created_at":"2026-01-15T12:00:00.000Z"}"#;
    let headers = [
        ("X-Avatcado-Timestamp", "1768478400"),
        ("X-Avatcado-Signature", "sha256=25955277675a31f3d359c15a46157919663796bc6ecb9acfd5355fc7414bd920"),
    ];
    let clock = UNIX_EPOCH + Duration::from_secs(1768478400);
    let event = verifier.verify_at(body, headers, clock)?;
    assert!(matches!(event, WebhookEvent::Test { .. }));
    assert!(verifier.verify_at(b"changed", headers, clock).is_err());
    Ok(())
}
```

Handle `ValidationCompleted`, `ValidationFailed`, `BatchCompleted`, `Test` and `Unknown`. Verify the signed body before acting. Record the account and `event.job_id()` atomically with the event before acknowledging it. Replays can have different delivery IDs. Ignore unsupported events and acknowledge duplicates without repeating side effects.

**Test and live keys share the account webhook configuration.** Delivery tests and replays may contact a real receiver. Queued checks require a live key, an eligible account and an enabled webhook. Test keys cannot queue work.

## Configure reliability

Reuse a client. `timeout` defaults to ten seconds per attempt and `total_timeout` to thirty seconds across all attempts. The default `max_retries` is zero. Configure up to ten retries, with `max_retry_delay` defaulting to five seconds. Drop the request future to stop HTTP work or a retry delay. If you spawn it, abort the task explicitly. Dropping a Tokio join handle detaches the task.

Only reads can retry ambiguous network failures, timeouts, 502, 503 or 504. Writes can retry an explicit `429 burst_limit_exceeded` refusal before dispatch. Never blindly repeat a submission or delivery after an uncertain result. Inspect the optional `retry_after`, remaining quota and reset time before planning more work.

A malformed or repeated `Retry-After` header stops retries. If a batch omits rows or the registry metadata conflicts, the SDK reports `ErrorKind::InvalidResponse`. Keep the decision pending.

Use `request_id` for an opaque trace and `on_attempt` for bounded metrics. Keep identifiers, URLs, credentials, signatures and customer data out of diagnostics. The [integration guide](https://github.com/avatcado/avatcado-rust/blob/main/docs/api.md) covers metadata, custom transports, errors and webhooks.

Maintained by Remco de Jongh. [MIT license](https://github.com/avatcado/avatcado-rust/blob/main/LICENSE).
