use std::net::TcpListener;

use volo_http::Address;
use volo_http::server::extract::Json;
use volo_http::server::route::post;
use volo_http::server::{Router, Server};

use crate::http_client::run_http_bench;
use crate::stats::{BenchConfig, BenchResult, EchoPayload, EchoReply};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

async fn echo_handler(Json(req): Json<EchoPayload>) -> Json<EchoReply> {
    Json(EchoReply { id: req.id, payload: req.payload, ok: true })
}

pub async fn run(config: &BenchConfig) -> Result<BenchResult, BoxError> {
    let probe = TcpListener::bind("127.0.0.1:0")?;
    let addr = probe.local_addr()?;
    drop(probe);

    let router = Router::new().route("/echo", post(echo_handler));
    let server = tokio::spawn(async move {
        let _ = Server::new(router).run(Address::Ip(addr)).await;
    });

    let result = run_http_bench("volo-http", addr, config).await;
    server.abort();
    result
}
