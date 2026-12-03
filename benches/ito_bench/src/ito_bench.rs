mod api {
    #![expect(dead_code, reason = "generated code exposes full client and server API")]
    include!(concat!(env!("OUT_DIR"), "/ito_gen.rs"));
}

use std::borrow::Cow;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use api::{EchoClient, EchoReq, EchoResp, EchoServer, EchoService};
use futures::future::BoxFuture;
use ito::transport::{HttpClient, TcpClient, serve_http, serve_tcp};
use ito::{App, BoxError, Cx, Request, Response, Router, RpcError, Service};
use tokio::net::TcpListener;

use crate::stats::{BenchConfig, BenchResult, HTTP_HARNESS, Samples, TCP_HARNESS, Timer, join};

#[derive(Clone)]
struct EchoHandler;

impl EchoService for EchoHandler {
    async fn echo<'a>(&self, _cx: &mut Cx, req: EchoReq<'a>) -> Result<EchoResp<'a>, RpcError> {
        Ok(EchoResp { id: req.id, payload: req.payload, ok: true })
    }
}

pub async fn run_tcp(config: &BenchConfig) -> Result<BenchResult, BoxError> {
    let running = App::new("ito-tcp-bench").start().await?;
    let server = serve(running, |listener, shutdown| {
        Box::pin(async move {
            serve_tcp(listener, Router::new().mount(EchoServer::new(EchoHandler)), shutdown).await?;
            Ok(())
        })
    })
    .await?;

    let addr = server.addr;
    let result = measure(TCP_HARNESS, config, move || connect_tcp(addr)).await;
    server.stop().await;
    result
}

pub async fn run_http(config: &BenchConfig) -> Result<BenchResult, BoxError> {
    let running = App::new("ito-http-bench").start().await?;
    let server = serve(running, |listener, shutdown| {
        Box::pin(async move {
            serve_http(listener, Router::new().mount(EchoServer::new(EchoHandler)), shutdown).await?;
            Ok(())
        })
    })
    .await?;

    let addr = server.addr;
    let result = measure(HTTP_HARNESS, config, move || connect_http(addr)).await;
    server.stop().await;
    result
}

async fn connect_tcp(addr: SocketAddr) -> Result<TcpClient, BoxError> {
    Ok(TcpClient::connect(addr).await?)
}

async fn connect_http(addr: SocketAddr) -> Result<HttpClient, BoxError> {
    Ok(HttpClient::new(addr))
}

struct Server {
    addr: SocketAddr,
    running: ito::Running,
}

impl Server {
    async fn stop(self) {
        self.running.stop().await;
    }
}

async fn serve(
    running: ito::Running,
    start: impl Fn(TcpListener, ito::Shutdown) -> BoxFuture<'static, Result<(), BoxError>> + 'static,
) -> Result<Server, BoxError> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let shutdown = running.shutdown().clone();
    running.tasks().spawn("bench", start(listener, shutdown));
    Ok(Server { addr, running })
}

async fn measure<S, F, Fut>(name: &str, config: &BenchConfig, connect: F) -> Result<BenchResult, BoxError>
where
    S: Service<Cx, Request, Response = Response, Error = RpcError> + Send + 'static,
    F: Fn() -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Result<S, BoxError>> + Send,
{
    let payload = Arc::new(config.make_payload());
    let mut cx = Cx::new();
    let warmup = EchoClient::new(connect().await?);
    for id in 0..config.warmup_requests as u64 {
        let _ = warmup.echo(&mut cx, EchoReq { id, payload: Cow::Owned(payload.to_string()) }).await?;
    }
    drop(warmup);

    let timer = Timer::start(config);
    let handles = (0..config.concurrency)
        .map(|worker| {
            let payload = Arc::clone(&payload);
            let connect = connect.clone();
            tokio::spawn(async move {
                let mut samples = Samples::default();
                let Ok(service) = connect().await else { return Samples::failed() };
                let client = EchoClient::new(service);
                let mut cx = Cx::new();
                let mut id = worker as u64;
                while !timer.is_over() {
                    let started = Instant::now();
                    let req = EchoReq { id, payload: Cow::Owned(payload.to_string()) };
                    id = id.wrapping_add(1);
                    let is_ok = client.echo(&mut cx, req).await.is_ok_and(|resp| resp.ok);
                    samples.record(started, is_ok);
                }
                samples
            })
        })
        .collect();
    Ok(join(handles).await.summarize(name, timer.elapsed()))
}
