use std::sync::Arc;
use std::time::Instant;

use bench_schema::bench_proto as pb;
use pb::echo_client::EchoClient;
use pb::echo_server::{Echo, EchoServer};
use pb::{EchoReq, EchoResp};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tonic::transport::Server;
use tonic::{Request, Response, Status};

use crate::stats::{BenchConfig, BenchResult, CONNECT_DEADLINE, CONNECT_POLL, Samples, Timer, join};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Default)]
struct EchoImpl;

#[tonic::async_trait]
impl Echo for EchoImpl {
    async fn echo(&self, request: Request<EchoReq>) -> Result<Response<EchoResp>, Status> {
        let req = request.into_inner();
        Ok(Response::new(EchoResp { id: req.id, payload: req.payload, ok: true }))
    }
}

async fn connect_when_listening(endpoint: &str) -> Result<EchoClient<tonic::transport::Channel>, BoxError> {
    let deadline = Instant::now() + CONNECT_DEADLINE;
    loop {
        match EchoClient::connect(endpoint.to_owned()).await {
            Ok(client) => return Ok(client),
            Err(err) if Instant::now() >= deadline => return Err(Box::new(err)),
            Err(_) => tokio::time::sleep(CONNECT_POLL).await,
        }
    }
}

pub async fn run(config: &BenchConfig) -> Result<BenchResult, BoxError> {
    let probe = TcpListener::bind("127.0.0.1:0").await?;
    let addr = probe.local_addr()?;
    drop(probe);

    let (tx, rx) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let _ = Server::builder()
            .add_service(EchoServer::new(EchoImpl))
            .serve_with_shutdown(addr, async {
                let _ = rx.await;
            })
            .await;
    });

    let endpoint = format!("http://{addr}");
    let mut client = connect_when_listening(&endpoint).await?;

    let payload = Arc::new(config.make_payload());
    for i in 0..config.warmup_requests {
        let req = EchoReq { id: i as u64, payload: (*payload).clone() };
        let _ = client.echo(req).await?;
    }

    let timer = Timer::start(config);
    let handles = (0..config.concurrency)
        .map(|worker| {
            let mut client = client.clone();
            let payload = Arc::clone(&payload);
            tokio::spawn(async move {
                let mut samples = Samples::default();
                let mut id = worker as u64;
                while !timer.is_over() {
                    let started = Instant::now();
                    let req = EchoReq { id, payload: payload.to_string() };
                    id = id.wrapping_add(1);
                    let is_ok = client.echo(req).await.is_ok_and(|resp| resp.into_inner().ok);
                    samples.record(started, is_ok);
                }
                samples
            })
        })
        .collect();
    let samples = join(handles).await;
    let _ = tx.send(());
    let _ = server.await;
    Ok(samples.summarize("tonic", timer.elapsed()))
}
