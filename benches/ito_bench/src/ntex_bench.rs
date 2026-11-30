use std::net::TcpListener;
use std::sync::mpsc;

use ntex::web;

use crate::http_client::run_http_bench;
use crate::stats::{BenchConfig, BenchResult, EchoPayload, EchoReply};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

async fn echo_handler(req: web::types::Json<EchoPayload>) -> web::types::Json<EchoReply> {
    let req = req.into_inner();
    web::types::Json(EchoReply { id: req.id, payload: req.payload, ok: true })
}

pub async fn run(config: &BenchConfig) -> Result<BenchResult, BoxError> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let (ready_tx, ready_rx) = mpsc::channel();

    let handle = std::thread::spawn(move || {
        let sys = ntex::rt::System::new("ntex-bench", ntex::rt::DefaultRuntime);
        sys.block_on(async move {
            let server = match web::HttpServer::new(async |_| web::App::new().route("/echo", web::post().to(echo_handler)))
                .listen(listener, ntex::SharedCfg::default())
            {
                Ok(s) => s.run(),
                Err(_) => return,
            };
            let _ = ready_tx.send(server.clone());
            let _ = server.await;
        });
    });

    let server_handle = ready_rx.recv().map_err(|_| "ntex server failed to start")?;
    let result = run_http_bench("ntex", addr, config).await;
    let _ = server_handle.stop(false).await;
    let _ = handle.join();
    result
}
