use std::time::{Duration, Instant};

use ito_core::{Cx, Layer, PipelineWaiter, Pipeliner, Request, Response, Routable, RpcError, Service};

#[derive(Debug, Clone, Copy)]
pub struct TimeoutLayer {
    timeout: Duration,
}

impl TimeoutLayer {
    #[must_use]
    pub const fn new(timeout: Duration) -> Self {
        Self { timeout }
    }
}

impl<S> Layer<S> for TimeoutLayer {
    type Output = Timeout<S>;

    fn layer(self, inner: S) -> Self::Output {
        Timeout { inner, timeout: self.timeout }
    }
}

#[derive(Debug, Clone)]
pub struct Timeout<S> {
    inner: S,
    timeout: Duration,
}

impl<S> Service<Cx, Request> for Timeout<S>
where
    S: Service<Cx, Request, Response = Response, Error = RpcError>,
{
    type Response = Response;
    type Error = RpcError;

    async fn call(&self, cx: &mut Cx, req: Request) -> Result<Self::Response, Self::Error> {
        let budget = match cx.remaining() {
            Some(remaining) => remaining.min(self.timeout),
            None => self.timeout,
        };
        if budget.is_zero() {
            return Err(RpcError::deadline_exceeded("request deadline expired"));
        }
        cx.set_deadline(Instant::now().checked_add(budget));
        match tokio::time::timeout(budget, self.inner.call(cx, req)).await {
            Ok(outcome) => outcome,
            Err(_) => {
                let elapsed_ms = budget.as_millis();
                Err(RpcError::deadline_exceeded(format!("timed out after {elapsed_ms}ms")))
            }
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct TraceLayer;

impl<S> Layer<S> for TraceLayer {
    type Output = Trace<S>;

    fn layer(self, inner: S) -> Self::Output {
        Trace { inner }
    }
}

#[derive(Debug, Clone)]
pub struct Trace<S> {
    inner: S,
}

impl<S> Service<Cx, Request> for Trace<S>
where
    S: Service<Cx, Request, Response = Response, Error = RpcError>,
{
    type Response = Response;
    type Error = RpcError;

    async fn call(&self, cx: &mut Cx, req: Request) -> Result<Self::Response, Self::Error> {
        let started = Instant::now();
        let request_id = cx.request_id();
        let service = req.target.service_name().unwrap_or("cap").to_owned();
        let method = req.method.clone();
        let outcome = self.inner.call(cx, req).await;
        let elapsed_ms = started.elapsed().as_millis();
        match &outcome {
            Ok(_) => tracing::info!(%request_id, %service, %method, elapsed_ms, "rpc ok"),
            Err(error) => {
                let code = error.code;
                tracing::warn!(%request_id, %service, %method, elapsed_ms, %code, %error, "rpc err");
            }
        }
        outcome
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RetryLayer {
    max_attempts: usize,
    backoff: Duration,
}

impl RetryLayer {
    #[must_use]
    pub const fn new(max_attempts: usize, backoff: Duration) -> Self {
        Self { max_attempts, backoff }
    }
}

impl<S> Layer<S> for RetryLayer {
    type Output = Retry<S>;

    fn layer(self, inner: S) -> Self::Output {
        Retry { inner, max_attempts: self.max_attempts.max(1), backoff: self.backoff }
    }
}

#[derive(Debug, Clone)]
pub struct Retry<S> {
    inner: S,
    max_attempts: usize,
    backoff: Duration,
}

impl<S> Service<Cx, Request> for Retry<S>
where
    S: Service<Cx, Request, Response = Response, Error = RpcError>,
{
    type Response = Response;
    type Error = RpcError;

    async fn call(&self, cx: &mut Cx, req: Request) -> Result<Self::Response, Self::Error> {
        if !cx.is_idempotent() || self.max_attempts <= 1 {
            return self.inner.call(cx, req).await;
        }
        let mut attempt = 0;
        loop {
            attempt += 1;
            let outcome = self.inner.call(cx, req.clone()).await;
            match outcome {
                Ok(res) => return Ok(res),
                Err(error) if attempt < self.max_attempts && error.code.is_retryable() => {
                    tokio::time::sleep(self.backoff).await;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl<S: Routable> Routable for Timeout<S> {
    const NAME: &'static str = S::NAME;
}

impl<S: Routable> Routable for Trace<S> {
    const NAME: &'static str = S::NAME;
}

impl<S: Routable> Routable for Retry<S> {
    const NAME: &'static str = S::NAME;
}

impl<S: Pipeliner> Pipeliner for Timeout<S> {
    fn start_pipeline(&self, cx: &mut Cx, req: Request) -> Result<(u64, PipelineWaiter), RpcError> {
        self.inner.start_pipeline(cx, req)
    }
}

impl<S: Pipeliner> Pipeliner for Trace<S> {
    fn start_pipeline(&self, cx: &mut Cx, req: Request) -> Result<(u64, PipelineWaiter), RpcError> {
        self.inner.start_pipeline(cx, req)
    }
}

impl<S: Pipeliner> Pipeliner for Retry<S> {
    fn start_pipeline(&self, cx: &mut Cx, req: Request) -> Result<(u64, PipelineWaiter), RpcError> {
        self.inner.start_pipeline(cx, req)
    }
}
