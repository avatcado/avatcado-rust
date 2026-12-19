#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

macro_rules! redacted {
    ($($name:ident),+ $(,)?) => {$(
        impl std::fmt::Debug for $name {
            fn fmt(&self, f:&mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!(stringify!($name), "(redacted)"))
            }
        }
    )+};
}

mod batch;
mod client;
mod error;
mod evidence;
mod models;
mod registries;
mod signature;
pub mod testing;
mod transport;
mod webhooks;

pub use batch::*;
pub use client::{Attempt, Client, ClientBuilder, Request, Vat, VatOptions};
pub use error::{Error, ErrorInfo, ErrorKind, FieldIssue, Result};
pub use models::*;
pub use registries::*;
pub use signature::*;
pub use transport::{HttpRequest, HttpResponse, Transport, TransportError, TransportFuture};
pub use webhooks::*;
