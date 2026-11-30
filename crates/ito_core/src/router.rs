use std::collections::HashMap;
use std::sync::Arc;

use crate::cap::{Capability, Target};
use crate::cx::Cx;
use crate::error::RpcError;
use crate::frame::{Request, Response};
use crate::service::Service;

pub trait Routable {
    const NAME: &'static str;
}

#[derive(Clone, Default)]
pub struct Router {
    routes: Arc<HashMap<String, Capability>>,
}

impl std::fmt::Debug for Router {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut names: Vec<&str> = self.routes.keys().map(String::as_str).collect();
        names.sort_unstable();
        f.debug_struct("Router").field("services", &names).finish()
    }
}

impl Router {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn route<S>(mut self, name: impl Into<String>, service: S) -> Self
    where
        S: Service<Cx, Request, Response = Response, Error = RpcError> + 'static,
    {
        let map = Arc::make_mut(&mut self.routes);
        map.insert(name.into(), Capability::new(service));
        self
    }

    #[must_use]
    pub fn mount<S>(self, service: S) -> Self
    where
        S: Routable + Service<Cx, Request, Response = Response, Error = RpcError> + 'static,
    {
        self.route(S::NAME, service)
    }

    #[must_use]
    pub fn merge(mut self, other: Self) -> Self {
        let map = Arc::make_mut(&mut self.routes);
        for (name, service) in other.routes.iter() {
            map.insert(name.clone(), service.clone());
        }
        self
    }

    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.routes.contains_key(name)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.routes.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.routes.is_empty()
    }
}

impl Service<Cx, Request> for Router {
    type Response = Response;
    type Error = RpcError;

    async fn call(&self, cx: &mut Cx, mut req: Request) -> Result<Self::Response, Self::Error> {
        match &req.target {
            Target::Cap(cap_id) => {
                let id = *cap_id;
                let Some(cap) = cx.caps().get(id) else {
                    return Err(RpcError::not_found(format!("unknown capability {}", id.0)));
                };
                req.target = Target::service("");
                cap.call(cx, req).await
            }
            Target::Service(name) => {
                let Some(service) = self.routes.get(name.as_str()) else {
                    return Err(RpcError::not_found(format!("unknown service `{name}`")));
                };
                service.call(cx, req).await
            }
            Target::Pipeline(call_id) => {
                let msg = format!("unresolved pipelined call {call_id}");
                Err(RpcError::protocol(msg))
            }
        }
    }
}
