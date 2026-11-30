use axum::routing::post;
use axum::{Json, Router};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use crate::http_client::run_http_bench;
use crate::stats::{BenchConfig, BenchResult, EchoPayload, EchoReply};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

async fn echo_handler(Json(req): Json<EchoPayload>) -> Json<EchoReply> {
    Json(EchoReply { id: req.id, payload: req.payload, ok: true })
}

pub async fn run(config: &BenchConfig) -> Result<BenchResult, BoxError> {
    let app = Router::new().route("/echo", post(echo_handler));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (tx, rx) = oneshot::channel::<()>();

    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
    });

    let result = run_http_bench("axum", addr, config).await;
    let _ = tx.send(());
    let _ = server.await;
    result
}
