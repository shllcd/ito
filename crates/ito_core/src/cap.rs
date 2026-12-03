use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::oneshot;
use tyx::Type;

use crate::cx::Cx;
use crate::error::RpcError;
use crate::frame::{Request, Response};
use crate::service::Service;
use crate::{BoxFuture, decode, encode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Type)]
#[cfg_attr(feature = "json", derive(serde::Serialize, serde::Deserialize))]
pub struct CapId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq, Type)]
pub enum Target {
    Service(String),
    Cap(CapId),
    Pipeline(u64),
}

impl Target {
    #[must_use]
    pub fn service(name: impl Into<String>) -> Self {
        Self::Service(name.into())
    }

    #[must_use]
    pub fn service_name(&self) -> Option<&str> {
        match self {
            Self::Service(name) => Some(name.as_str()),
            Self::Cap(_) | Self::Pipeline(_) => None,
        }
    }
}

pub trait DynService: Send + Sync {
    fn call_dyn<'a>(&'a self, cx: &'a mut Cx, req: Request) -> BoxFuture<'a, Result<Response, RpcError>>;
}

impl<S> DynService for S
where
    S: Service<Cx, Request, Response = Response, Error = RpcError> + 'static,
{
    fn call_dyn<'a>(&'a self, cx: &'a mut Cx, req: Request) -> BoxFuture<'a, Result<Response, RpcError>> {
        Box::pin(self.call(cx, req))
    }
}

#[derive(Clone)]
pub struct Capability(Arc<dyn DynService>);

impl Capability {
    #[must_use]
    pub fn new<S>(service: S) -> Self
    where
        S: Service<Cx, Request, Response = Response, Error = RpcError> + 'static,
    {
        Self(Arc::new(service))
    }

    pub async fn call(&self, cx: &mut Cx, req: Request) -> Result<Response, RpcError> {
        self.0.call_dyn(cx, req).await
    }
}

impl std::fmt::Debug for Capability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Capability(..)")
    }
}

#[derive(Clone, Default)]
pub struct CapTable {
    next_id: Arc<AtomicU64>,
    entries: Arc<Mutex<HashMap<CapId, Capability>>>,
}

impl CapTable {
    #[must_use]
    pub fn new() -> Self {
        Self { next_id: Arc::new(AtomicU64::new(1)), entries: Arc::new(Mutex::new(HashMap::new())) }
    }

    #[must_use]
    pub fn insert(&self, capability: Capability) -> CapId {
        let id = CapId(self.next_id.fetch_add(1, Ordering::Relaxed));
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        guard.insert(id, capability);
        id
    }

    #[must_use]
    pub fn get(&self, id: CapId) -> Option<Capability> {
        let guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        guard.get(&id).cloned()
    }

    pub fn remove(&self, id: CapId) {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        guard.remove(&id);
    }
}

#[derive(Debug, Clone)]
pub struct CapProxy<S> {
    service: S,
    cap_id: CapId,
}

impl<S> CapProxy<S> {
    #[must_use]
    pub const fn new(service: S, cap_id: CapId) -> Self {
        Self { service, cap_id }
    }

    #[must_use]
    pub const fn cap_id(&self) -> CapId {
        self.cap_id
    }
}

impl<S> Service<Cx, Request> for CapProxy<S>
where
    S: Service<Cx, Request, Response = Response, Error = RpcError>,
{
    type Response = Response;
    type Error = RpcError;

    async fn call(&self, cx: &mut Cx, mut req: Request) -> Result<Self::Response, Self::Error> {
        req.target = Target::Cap(self.cap_id);
        self.service.call(cx, req).await
    }
}

#[derive(Debug, Clone)]
pub struct PipelineProxy<S> {
    service: S,
    parent_call_id: u64,
}

impl<S> PipelineProxy<S> {
    #[must_use]
    pub const fn new(service: S, parent_call_id: u64) -> Self {
        Self { service, parent_call_id }
    }

    #[must_use]
    pub const fn parent_call_id(&self) -> u64 {
        self.parent_call_id
    }
}

impl<S> Service<Cx, Request> for PipelineProxy<S>
where
    S: Service<Cx, Request, Response = Response, Error = RpcError>,
{
    type Response = Response;
    type Error = RpcError;

    async fn call(&self, cx: &mut Cx, mut req: Request) -> Result<Self::Response, Self::Error> {
        req.target = Target::Pipeline(self.parent_call_id);
        self.service.call(cx, req).await
    }
}

pub struct PipelineWaiter {
    rx: oneshot::Receiver<Result<Response, RpcError>>,
}

impl PipelineWaiter {
    #[must_use]
    pub const fn new(rx: oneshot::Receiver<Result<Response, RpcError>>) -> Self {
        Self { rx }
    }

    pub async fn wait(self) -> Result<Response, RpcError> {
        self.rx.await.unwrap_or_else(|_| Err(RpcError::unavailable("pipelined call dropped")))
    }
}

pub trait Pipeliner: Service<Cx, Request, Response = Response, Error = RpcError> + Clone {
    fn start_pipeline(&self, cx: &mut Cx, req: Request) -> Result<(u64, PipelineWaiter), RpcError>;
}

pub fn encode_cap_response(cx: &mut Cx, cap: Capability) -> Result<Response, RpcError> {
    let id = cx.export_cap(cap);
    let payload = encode(&id)?;
    Ok(Response { payload, exported_cap: Some(id) })
}

pub fn decode_cap_response(response: &Response) -> Result<CapId, RpcError> {
    if let Some(id) = response.exported_cap {
        return Ok(id);
    }
    decode::<CapId>(&response.payload)
}
