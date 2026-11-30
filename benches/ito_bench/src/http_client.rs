use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use http::{Method, Request, header};
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

use crate::stats::{BenchConfig, BenchResult, CONNECT_DEADLINE, CONNECT_POLL, EchoPayload, EchoReply, Samples, Timer, join};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

pub async fn run_http_bench(name: &str, addr: SocketAddr, config: &BenchConfig) -> Result<BenchResult, BoxError> {
    let sample = EchoPayload { id: 1, payload: config.make_payload() };
    let body = Arc::new(Bytes::from(serde_json::to_vec(&sample)?));

    let mut warmup_conn = HttpJsonConn::connect_when_listening(addr).await?;
    for _ in 0..config.warmup_requests {
        let _ = warmup_conn.echo(body.clone()).await?;
    }
    drop(warmup_conn);

    let timer = Timer::start(config);
    let handles = (0..config.concurrency)
        .map(|_| {
            let body = Arc::clone(&body);
            tokio::spawn(async move { run_worker(addr, body, timer).await })
        })
        .collect();
    let samples = join(handles).await;
    Ok(samples.summarize(name, timer.elapsed()))
}

async fn run_worker(addr: SocketAddr, body: Arc<Bytes>, timer: Timer) -> Samples {
    let mut samples = Samples::default();
    let mut conn = match HttpJsonConn::connect(addr).await {
        Ok(conn) => conn,
        Err(_) => return Samples::failed(),
    };
    while !timer.is_over() {
        let started = Instant::now();
        let is_ok = conn.echo(Arc::clone(&body)).await.is_ok_and(|reply| reply.ok);
        samples.record(started, is_ok);
    }
    samples
}

struct HttpJsonConn {
    sender: http1::SendRequest<Full<Bytes>>,
}

impl HttpJsonConn {
    async fn connect_when_listening(addr: SocketAddr) -> Result<Self, BoxError> {
        let deadline = Instant::now() + CONNECT_DEADLINE;
        loop {
            match Self::connect(addr).await {
                Ok(conn) => return Ok(conn),
                Err(err) if Instant::now() >= deadline => return Err(err),
                Err(_) => tokio::time::sleep(CONNECT_POLL).await,
            }
        }
    }

    async fn connect(addr: SocketAddr) -> Result<Self, BoxError> {
        let stream = TcpStream::connect(addr).await?;
        let _ = stream.set_nodelay(true);
        let io = TokioIo::new(stream);
        let (sender, conn) = http1::handshake(io).await?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        Ok(Self { sender })
    }

    async fn echo(&mut self, body: Arc<Bytes>) -> Result<EchoReply, BoxError> {
        self.sender.ready().await?;
        let req = Request::builder()
            .method(Method::POST)
            .uri("/echo")
            .header(header::HOST, "localhost")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Full::new(Bytes::clone(&body)))?;
        let resp = self.sender.send_request(req).await?;
        let collected = resp.into_body().collect().await?.to_bytes();
        let reply: EchoReply = serde_json::from_slice(&collected)?;
        Ok(reply)
    }
}
