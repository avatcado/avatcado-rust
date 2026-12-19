use std::{collections::BTreeMap, future::Future, pin::Pin, time::Duration};

pub(crate) const MAX_BYTES: usize = 2 * 1024 * 1024;

/// A single sensitive exchange. Never log the headers, URL or body.
#[derive(Clone)]
#[non_exhaustive]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
}

#[derive(Clone)]
#[non_exhaustive]
pub struct HttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}
impl HttpResponse {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: BTreeMap::new(),
            body: body.into(),
        }
    }
    #[must_use]
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.insert_header(name.to_ascii_lowercase(), value.into());
        self
    }

    fn insert_header(&mut self, name: String, value: String) {
        // Never pick the shorter of two conflicting waits.
        self.headers
            .entry(name)
            .and_modify(|old| old.clear())
            .or_insert(value);
    }

    pub(crate) fn normalize_headers(&mut self) {
        if self
            .headers
            .keys()
            .any(|key| key.bytes().any(|b| b.is_ascii_uppercase()))
        {
            for (name, value) in std::mem::take(&mut self.headers) {
                self.insert_header(name.to_ascii_lowercase(), value);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransportError {
    Network,
    Timeout,
    InvalidResponse,
}

pub type TransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>>;

/// One cancellable HTTP attempt. Return HTTP errors as responses. Avoid retries and redirects.
pub trait Transport: Send + Sync {
    fn send(&self, request: HttpRequest) -> TransportFuture<'_>;
}

impl<F, Fut> Transport for F
where
    F: Fn(HttpRequest) -> Fut + Send + Sync,
    Fut: Future<Output = Result<HttpResponse, TransportError>> + Send + 'static,
{
    fn send(&self, request: HttpRequest) -> TransportFuture<'_> {
        Box::pin(self(request))
    }
}

#[cfg(feature = "http")]
pub(crate) fn default_transport() -> crate::Result<std::sync::Arc<dyn Transport>> {
    let client = reqwest::Client::builder()
        .tls_backend_rustls()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|_| crate::Error::argument())?;
    Ok(std::sync::Arc::new(move |request: HttpRequest| {
        let client = client.clone();
        async move {
            let classify = |err: reqwest::Error| {
                if err.is_timeout() {
                    TransportError::Timeout
                } else {
                    TransportError::Network
                }
            };
            let method = reqwest::Method::from_bytes(request.method.as_bytes())
                .map_err(|_| TransportError::InvalidResponse)?;
            let mut outgoing = client.request(method, request.url).timeout(request.timeout);
            for (name, value) in request.headers {
                outgoing = outgoing.header(name, value);
            }
            if let Some(body) = request.body {
                outgoing = outgoing.body(body);
            }
            let mut response = outgoing.send().await.map_err(classify)?;
            if response
                .content_length()
                .is_some_and(|len| len > MAX_BYTES as u64)
            {
                return Err(TransportError::InvalidResponse);
            }
            let mut reply = HttpResponse::new(response.status().as_u16(), Vec::new());
            for (name, value) in response.headers() {
                reply.insert_header(name.to_string(), value.to_str().unwrap_or_default().into());
            }
            loop {
                let bytes = match response.chunk().await {
                    Ok(Some(bytes)) => bytes,
                    Ok(None) => break,
                    // A broken error body must never become an eligible network retry.
                    Err(_) if reply.status >= 300 => {
                        reply.body.clear();
                        break;
                    }
                    Err(error) => return Err(classify(error)),
                };
                if bytes.len() > MAX_BYTES - reply.body.len() {
                    return Err(TransportError::InvalidResponse);
                }
                reply.body.extend_from_slice(&bytes);
            }
            Ok(reply)
        }
    }))
}

#[cfg(not(feature = "http"))]
pub(crate) fn default_transport() -> crate::Result<std::sync::Arc<dyn Transport>> {
    Err(crate::Error::argument())
}

redacted!(HttpRequest, HttpResponse);
