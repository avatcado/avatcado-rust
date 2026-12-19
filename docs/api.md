# Rust integration guide

Build a `Client` once in your backend. Read the API key from your application's secret store and pass it to `Client::new` or `Client::builder`. Clones reuse the same connection pool. Avoid exposing keys to browser or mobile applications. The default origin is `https://api.avatcado.com`. The only other accepted origin is an explicit `http://127.0.0.1:PORT` for isolated tests.

Each builder owns its inputs. Finish a call with `.send().await` inside a Tokio runtime with time enabled. Successful calls yield a `Response<T, M>` with `data`, typed `meta`, HTTP `status` and `rate_limit`. The [checkout app](../examples/checkout.rs) shows how to turn validation outcomes into decisions.

## Validation and rates

| Call | Data | Metadata |
| --- | --- | --- |
| `vat().validate(number)` | `VatValidation` | `VatMeta` |
| `vat().validate_batch(numbers)` | `VatBatch` | `BatchMeta` |
| `vat().submit(number)` | `Submission` | `RequestMeta` |
| `vat().submit_batch(numbers)` | `BatchSubmission` | `RequestMeta` |
| `eori().validate(number)` | `EoriValidation` | `EoriMeta` |
| `rates().list()` | `Vec<VatRates>` | `RatesMeta` |
| `rates().get(country)` | `VatRates` | `RequestMeta` |

Use `vat().validate` for VAT and Australian GST. All four VAT calls accept `requester_vat_number`, `cache` and `fallback`. An omitted flag delegates the choice to the server. Supplying a requester changes both defaults to off. Explicit `true` and `false` values work independently. EORI allows the cache flag alone. Pass a two-letter country code to `rates().get`. Rates use `serde_json::Number` in percentage points, so `21` represents 21 percent.

A completed check can have `valid == false`. A valid number can lack company information or an address. Inspect `source`, `source_status`, `cached`, `stale` and `cached_at` together. A cached result may be stale during an outage. A national fallback cannot establish a fresh VIES consultation. For a consultation, supply the requester and disable both caching and fallback. Keep `consultation_number` only when returned. A future status remains available in `SourceStatus::Unknown`.

A synchronous batch accepts 1 through 50 numbers. It retains order and duplicates. Inspect each `BatchItem::Checked` or `BatchItem::Failed`. The success count includes completed negative checks. Failed items include `ItemError` and `FailedMeta` with the submitted number.

Async validation requires an enabled webhook and an eligible live account. HTTP 202 acknowledges the submission. The HTTP trace in `meta.request_id` and the queued job ID serve separate purposes. Match `Submission.request_id` with the signed callback's `meta.request_id`. For a batch, match `BatchSubmission.batch_id`. A batch accepts up to 200 submissions on Pro and 1,000 on Business. Handle `rejected` entries immediately. A missing batch ID means no work was accepted and no callback follows. See [async validation](https://docs.avatcado.com/async-validation).

## Account webhooks

All methods below live under `webhooks()` and return `RequestMeta` alongside data. Account settings apply to both test and live keys. Confirm the recipient before sending a test delivery or replay.

| Call | Data | Behavior |
| --- | --- | --- |
| `get_config()` | `WebhookConfig` | Contains the signing secret. Keep it private. |
| `put_config(url)` | `WebhookConfig` | Supply `.enabled(false)` to disable delivery. Omitting the flag enables delivery even on an update. |
| `delete_config()` | `DeletedWebhook` | Removes the configuration and secret. History remains. |
| `test()` | `WebhookAttempt` | Check `success` and the receiver's optional `status_code` even on HTTP 200. |
| `list_deliveries()` | `DeliveryPage` | Newest first. Set `.limit(20)` to request the default page size. Allowed sizes are 1 through 50. |
| `get_delivery(id)` | `WebhookDelivery` | Sensitive historical payload, headers and response body. |
| `replay(id)` | `WebhookAttempt` | Sends a saved event to the current endpoint. |

Use `.status(DeliveryStatus::Failed)` or `.status(DeliveryStatus::Success)` to filter deliveries. Preserve that filter on the next page. If `page.data.next_cursor()` returns `Some(id)`, pass `.cursor(id)` on a new list request. Delivery IDs are UUIDs.

Supply the original bytes and all header occurrences to [the signed callback verifier](../README.md#verify-signed-callbacks). It authenticates the timestamp, a dot and the raw body with HMAC-SHA256 before decoding JSON. Use a complete `X-Avatcado-Timestamp` and `X-Avatcado-Signature` pair. Legacy `X-Vatly-` names are accepted when current names are absent. Duplicate signing headers fail verification. The timestamp tolerance defaults to five minutes in either direction and can be reduced.

Select the action from the signed event. The separate event header is unsigned. Failed validations carry a typed `ItemError`. Batch callbacks can have partial historical metadata. Persist the account and signed `job_id()` atomically with the event before acknowledging it. A replay can change the delivery ID. Acknowledge duplicate jobs without applying the same effects again. Test events have no job. Ignore unrecognized event types until supported. See [webhook delivery](https://docs.avatcado.com/webhooks).

## Errors and timing

Treat missing batch entries, mismatched summaries and contradictory cache flags as unresolved. A cached result needs its original timestamp. Unknown source statuses remain available for your application to review. A queued job needs a UUID to match its signed callback. Earlier batch callbacks can omit registry fields.

Match `error.kind()` first. Additional information is available from `code()`, `status()`, `request_id()`, `validation_id()`, `rate_limit()` and `info()`. Local failures have no HTTP status. A malformed reply keeps its HTTP status when available. The SDK discards incomplete rejection bodies and suppresses unsafe error codes and links. Documentation links must point to the matching error at `docs.avatcado.com`. Upgrade links must point to the Avatcado billing dashboard. Server messages, submitted numbers, URLs and field issues are untrusted and may contain private data.

| `ErrorKind` | Application response |
| --- | --- |
| `InvalidArgument` | Fix the local arguments or client configuration. |
| `InvalidInput` | Correct submitted values or account settings. Inspect the API code. |
| `Unauthorized`, `Forbidden` | Check credentials, key mode, plan and permissions. |
| `NotFound` | Check the requested resource or webhook configuration. |
| `RateLimited` | Distinguish a burst refusal from a monthly quota limit. |
| `Unavailable`, `Network`, `Timeout` | Keep the outcome pending or ask for a later attempt. |
| `InvalidResponse` | Reject malformed success bodies, unexpected statuses and oversized responses. |
| `InvalidWebhook` | Reject the event without processing it. |
| `Other` or a future kind | Fail safely and investigate using protected diagnostics. |

`RateLimit` includes optional monthly limits, remaining quota, reset time, burst counters and `retry_after`. A test validation may omit every field. Automatic retries default to zero. Set `max_retries` from zero through ten. Network errors, timeouts and 502, 503 or 504 on reads can retry. Writes can retry an explicit `429 burst_limit_exceeded` refusal. An uncertain submission, delivery or replay can still take effect after a timeout.

The default deadlines are ten seconds per attempt and thirty seconds for the whole call. Set positive durations up to one day with `timeout` and `total_timeout`. Retry waits use `Retry-After` when present and exponential backoff with jitter otherwise. The SDK declines a retry if the wait exceeds `max_retry_delay` or the remaining budget. Drop the in-flight future to cancel the exchange or delay. Abort spawned tasks explicitly.

## Transport and tracing

Set `request_id` before sending to supply 1 through 128 visible ASCII bytes. Otherwise the SDK generates an opaque ID shared across all attempts. A synchronous `on_attempt` observer receives the operation name, attempt number, elapsed time, HTTP status, API code, retry decision and outgoing trace. Keep the observer short and use bounded metric labels such as the operation and status. Exclude identifiers, untrusted strings and payloads from logs.

A malformed or repeated `Retry-After` value prevents another attempt. Preserve conflicting delay headers as an invalid value when adapting another HTTP client. A truncated 401 retains its authentication failure. Discard its incomplete body before returning the status to the client.

The built-in transport uses reqwest and rustls with redirects, automatic proxy selection and transport retries disabled. The built-in transport stops reading after two MiB or rejects a larger declared size immediately. The same size limit applies to webhook verification. To supply an alternate transport, pass a trusted `Transport` or a `Fn(HttpRequest)` returning a cancellable future to `ClientBuilder::transport`. Dispatch a single attempt using the provided timeout. Deliver every HTTP status as an `HttpResponse` with lower-case header names. Reserve `TransportError` for failures without a usable HTTP response. Avoid background tasks that continue after cancellation.

For isolated tests pass `testing::MockTransport` with a sequence of replies. Clones share a queue. Call `assert_satisfied()` at the end to detect extra or missing attempts. The [offline example](../README.md#try-it-offline) works with either feature set.
