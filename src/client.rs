use crate::{
    Error, ErrorKind, HttpRequest, HttpResponse, RateLimit, Response, Result, Transport,
    TransportError, VatMeta, VatValidation,
    evidence::Evidence,
    models::{Envelope, unambiguous},
    transport::{MAX_BYTES, default_transport},
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{collections::BTreeMap, fmt, marker::PhantomData, sync::Arc, time::Duration};
use tokio::time::{Instant, sleep, timeout_at};
use uuid::Uuid;

const PRODUCTION: &str = "https://api.avatcado.com";
const ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Observation for a single attempt. Use bounded operation names and status codes in metrics.
#[derive(Clone)]
#[non_exhaustive]
pub struct Attempt {
    pub operation: &'static str,
    pub number: u8,
    pub status: Option<u16>,
    pub code: Option<String>,
    pub request_id: String,
    pub elapsed: Duration,
    pub will_retry: bool,
}

/// Share one client between tasks. Clones reuse the same underlying connection pool.
#[derive(Clone)]
pub struct Client(Arc<Inner>);

struct Inner {
    config: ClientBuilder,
    transport: Arc<dyn Transport>,
}

/// Configure the transport and request budgets before sharing a [`Client`].
pub struct ClientBuilder {
    key: String,
    origin: String,
    timeout: Duration,
    total: Duration,
    retries: u8,
    delay: Duration,
    transport: Option<Arc<dyn Transport>>,
    observer: Arc<dyn Fn(&Attempt) + Send + Sync>,
}

impl Client {
    /// Create a server-side client with the default HTTP transport and no automatic retries.
    ///
    /// Without the `http` feature, use [`Client::builder`] and [`ClientBuilder::transport`].
    pub fn new(api_key: impl Into<String>) -> Result<Self> {
        Self::builder(api_key).build()
    }

    /// Pass a backend secret or a test key explicitly. No environment variables are read.
    pub fn builder(api_key: impl Into<String>) -> ClientBuilder {
        ClientBuilder {
            key: api_key.into(),
            origin: PRODUCTION.into(),
            timeout: Duration::from_secs(10),
            total: Duration::from_secs(30),
            retries: 0,
            delay: Duration::from_secs(5),
            transport: None,
            observer: Arc::new(|_| {}),
        }
    }

    /// Prepare a VAT or GST validation request.
    pub fn vat(&self) -> Vat<'_> {
        Vat(self)
    }

    pub(crate) fn request<T: Evidence<M>, M, O>(
        &self,
        operation: &'static str,
        method: &'static str,
        path: impl Into<String>,
    ) -> Request<T, M, O> {
        Request {
            client: self.clone(),
            operation,
            method,
            path: path.into(),
            args: vec![],
            trace: None,
            expected: 200,
            invalid: false,
            validate: T::valid,
            kind: PhantomData,
        }
    }
}

impl ClientBuilder {
    /// Set an explicit loopback origin for isolated tests.
    #[must_use]
    pub fn base_url(mut self, value: impl Into<String>) -> Self {
        self.origin = value.into();
        self
    }
    /// Set the maximum duration of a single attempt. The default is ten seconds.
    #[must_use]
    pub fn timeout(mut self, value: Duration) -> Self {
        self.timeout = value;
        self
    }
    /// Bound the complete operation, including backoff. The default is thirty seconds.
    #[must_use]
    pub fn total_timeout(mut self, value: Duration) -> Self {
        self.total = value;
        self
    }
    /// Allow zero through ten retries when the outcome is safe to repeat. Defaults to zero.
    #[must_use]
    pub fn max_retries(mut self, value: u8) -> Self {
        self.retries = value;
        self
    }
    /// Decline a retry when the requested wait exceeds this threshold. Defaults to five seconds.
    #[must_use]
    pub fn max_retry_delay(mut self, value: Duration) -> Self {
        self.delay = value;
        self
    }
    /// Install a trusted [`Transport`] or async closure for one attempt at a time.
    #[must_use]
    pub fn transport(mut self, value: impl Transport + 'static) -> Self {
        self.transport = Some(Arc::new(value));
        self
    }
    /// Observe elapsed time and retry decisions. The observer should never block or panic.
    #[must_use]
    pub fn on_attempt(mut self, observer: impl Fn(&Attempt) + Send + Sync + 'static) -> Self {
        self.observer = Arc::new(observer);
        self
    }

    /// Validate the options and prepare the connection pool.
    pub fn build(mut self) -> Result<Client> {
        let local = self
            .origin
            .strip_prefix("http://127.0.0.1:")
            .is_some_and(|s| s.parse::<u16>().is_ok_and(|p| p != 0 && p.to_string() == s));
        let valid_time = |d: Duration| !d.is_zero() && d <= Duration::from_secs(86400);
        if (!local && self.origin != PRODUCTION)
            || self.retries > 10
            || !valid_time(self.timeout)
            || !valid_time(self.total)
            || !valid_header(&self.key, 4096)
        {
            return Err(Error::argument());
        }
        let transport = match self.transport.take() {
            Some(t) => t,
            None => default_transport()?,
        };
        Ok(Client(Arc::new(Inner {
            config: self,
            transport,
        })))
    }
}

fn valid_header(value: &str, max: usize) -> bool {
    (1..=max).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_graphic())
}

/// VAT validation, Australian GST checks and async jobs.
#[derive(Debug, Clone, Copy)]
pub struct Vat<'a>(pub(crate) &'a Client);
/// Marker for VAT-specific request options.
#[derive(Debug)]
pub struct VatOptions(());

impl Vat<'_> {
    /// A negative registry response is a completed validation.
    pub fn validate(
        &self,
        vat_number: impl Into<String>,
    ) -> Request<VatValidation, VatMeta, VatOptions> {
        self.0
            .request("validateVatNumber", "GET", "/v1/validate")
            .arg("vat_number", vat_number.into())
    }
}

/// A prepared API call. No request is sent until `send` is awaited.
#[must_use = "call .send().await to execute the request"]
pub struct Request<T, M, O = ()> {
    client: Client,
    operation: &'static str,
    method: &'static str,
    path: String,
    args: Vec<(&'static str, Value)>,
    trace: Option<String>,
    pub(crate) expected: u16,
    pub(crate) invalid: bool,
    validate: fn(&T, &M, Option<usize>) -> bool,
    kind: PhantomData<(T, M, O)>,
}

impl<T, M, O> fmt::Debug for Request<T, M, O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("operation", &self.operation)
            .finish_non_exhaustive()
    }
}

impl<T, M> Request<T, M, VatOptions> {
    /// When a requester is supplied, caching and national fallback default to off on the server.
    pub fn requester_vat_number(self, value: impl Into<String>) -> Self {
        self.arg("requester_vat_number", value.into())
    }
    /// Set a cache preference explicitly. Omit for the server default.
    pub fn cache(self, value: bool) -> Self {
        self.arg("cache", value)
    }
    /// Allow or decline national registry fallback when VIES is unavailable.
    pub fn fallback(self, value: bool) -> Self {
        self.arg("fallback", value)
    }
}

impl<T, M, O> Request<T, M, O> {
    /// Use one opaque trace across attempts, with 1 to 128 visible ASCII bytes.
    pub fn request_id(mut self, value: impl Into<String>) -> Self {
        self.trace = Some(value.into());
        self
    }

    pub(crate) fn arg(mut self, name: &'static str, value: impl Into<Value>) -> Self {
        self.args.retain(|(n, _)| *n != name);
        self.args.push((name, value.into()));
        self
    }

    fn prepare(&self, trace: &str) -> HttpRequest {
        let config = &self.client.0.config;
        let mut headers = BTreeMap::from([
            ("accept".into(), "application/json".into()),
            ("authorization".into(), format!("Bearer {}", config.key)),
            (
                "user-agent".into(),
                concat!("avatcado-rust/", env!("CARGO_PKG_VERSION")).into(),
            ),
            ("x-request-id".into(), trace.into()),
        ]);
        let mut url = format!("{}{}", config.origin, self.path);
        let mut body = None;
        if self.method == "GET" {
            for (index, (name, value)) in self.args.iter().enumerate() {
                url.push(if index == 0 { '?' } else { '&' });
                url.push_str(name);
                url.push('=');
                if let Some(text) = value.as_str() {
                    url.extend(utf8_percent_encode(text, ESCAPE));
                } else {
                    url.push_str(&value.to_string());
                }
            }
        } else if !self.args.is_empty() {
            headers.insert("content-type".into(), "application/json".into());
            let fields: serde_json::Map<String, Value> = self
                .args
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect();
            body = Some(Value::Object(fields).to_string().into_bytes());
        }
        HttpRequest {
            method: self.method,
            url,
            headers,
            body,
            timeout: config.timeout,
        }
    }
}

impl<T: DeserializeOwned, M: DeserializeOwned, O> Request<T, M, O> {
    /// Drop the future to cancel an active request or a retry wait.
    pub async fn send(mut self) -> Result<Response<T, M>> {
        let trace = self
            .trace
            .take()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        if self.invalid || !valid_header(&trace, 128) {
            return Err(Error::argument());
        }
        let config = &self.client.0.config;
        let deadline = Instant::now() + config.total;
        self.args.sort_by_key(|(name, _)| match *name {
            "requester_vat_number" | "cursor" => 1,
            "cache" | "status" => 2,
            "fallback" => 3,
            _ => 0,
        });
        let submitted = self
            .args
            .iter()
            .find(|(key, _)| *key == "vat_numbers")
            .and_then(|(_, value)| value.as_array())
            .map(Vec::len);
        let prepared = self.prepare(&trace);
        let read = self.method == "GET";
        let timed_out = || Error::local(ErrorKind::Timeout, Some(&trace), read);
        let mut number = 0;
        loop {
            number += 1;
            let start = Instant::now();
            let until = (start + config.timeout).min(deadline);
            if start >= until {
                return Err(timed_out());
            }
            let mut request = prepared.clone();
            request.timeout = until - start;
            let exchange = self.client.0.transport.send(request);
            let result = match timeout_at(until, exchange).await {
                Err(_) | Ok(Err(TransportError::Timeout)) => Err(timed_out()),
                Ok(Err(TransportError::Network)) => {
                    Err(Error::local(ErrorKind::Network, Some(&trace), read))
                }
                Ok(Err(TransportError::InvalidResponse)) => {
                    Err(Error::local(ErrorKind::InvalidResponse, Some(&trace), read))
                }
                Ok(Ok(response)) => decode(
                    response,
                    self.expected,
                    &trace,
                    read,
                    self.validate,
                    submitted,
                ),
            };
            let result = if Instant::now() >= until {
                Err(timed_out())
            } else {
                result
            };
            let retry = result
                .as_ref()
                .err()
                .filter(|err| err.retryable() && number <= config.retries)
                .map(|err| {
                    err.rate_limit()
                        .retry_after
                        .unwrap_or_else(|| jitter(number))
                })
                .filter(|delay| {
                    *delay <= config.delay
                        && *delay < deadline.saturating_duration_since(Instant::now())
                });
            (config.observer)(&Attempt {
                operation: self.operation,
                number,
                status: match &result {
                    Ok(success) => Some(success.status),
                    Err(error) => error.status(),
                },
                code: result.as_ref().err().map(|error| error.code().into()),
                request_id: trace.clone(),
                elapsed: start.elapsed(),
                will_retry: retry.is_some(),
            });
            match retry {
                Some(wait) => sleep(wait).await,
                None => return result,
            }
        }
    }
}

fn jitter(attempt: u8) -> Duration {
    let upper = (500_u128 << (attempt - 1)).min(8000);
    Duration::from_millis((Uuid::new_v4().as_u128() % upper) as u64 + 1)
}

fn decode<T: DeserializeOwned, M: DeserializeOwned>(
    mut response: HttpResponse,
    expected: u16,
    trace: &str,
    read: bool,
    validate: fn(&T, &M, Option<usize>) -> bool,
    submitted: Option<usize>,
) -> Result<Response<T, M>> {
    response.normalize_headers();
    let id = response
        .headers
        .get("x-request-id")
        .filter(|value| !value.is_empty())
        .map_or(trace, String::as_str);
    let rate_limit = RateLimit::parse(&response.headers);
    let invalid = || Error::malformed(response.status, id, rate_limit.clone());
    if response.body.len() > MAX_BYTES {
        return Err(invalid());
    }
    if (400..=599).contains(&response.status) {
        return Err(Error::http(
            response.status,
            &response.body,
            id,
            read,
            !response.headers.contains_key("retry-after") || rate_limit.retry_after.is_some(),
            rate_limit,
        ));
    }
    if response.status != expected {
        return Err(invalid());
    }
    let envelope: Envelope<T, M> = serde_json::from_slice(&response.body).map_err(|_| invalid())?;
    if !unambiguous(&envelope.extras) || !validate(&envelope.data, &envelope.meta, submitted) {
        return Err(invalid());
    }
    Ok(Response {
        data: envelope.data,
        meta: envelope.meta,
        status: expected,
        rate_limit,
    })
}

redacted!(Client, ClientBuilder, Attempt);
