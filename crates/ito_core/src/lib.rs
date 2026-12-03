mod app;
mod cap;
mod codec;
mod cx;
mod error;
pub mod frame;
#[cfg(feature = "json")]
mod json;
mod plugin;
mod resource;
mod router;
mod service;
mod shutdown;
mod tasks;

use std::pin::Pin;

pub use app::{App, Running, Setup};
pub use bytes::Bytes;
pub use cap::{CapId, CapProxy, CapTable, Capability, DynService, Target};
pub use cap::{PipelineProxy, PipelineWaiter, Pipeliner};
pub use cap::{decode_cap_response, encode_cap_response};
pub use codec::{MEDIA_TYPE, decode, encode};
pub use cx::Cx;
pub use error::{Code, RpcError};
pub use frame::{Request, Response};
#[cfg(feature = "json")]
pub use json::Json;

pub use plugin::Plugin;
pub use resource::Resource;
pub use router::{Routable, Router};
pub use service::{Identity, Layer, Pipeline, Service, Stack};
pub use shutdown::Shutdown;
pub use tasks::{Tasks, Wake};

#[cfg(feature = "json")]
pub use serde;
pub use time::OffsetDateTime as Timestamp;
pub use tyx;
pub use uuid::Uuid;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;
