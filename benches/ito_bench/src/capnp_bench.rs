use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Instant;

use capnp::capability::Promise;
use capnp_rpc::{RpcSystem, rpc_twoparty_capnp, twoparty};
use futures::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_util::compat::TokioAsyncReadCompatExt;

use crate::stats::{BenchConfig, BenchResult, Samples, Timer, join};
use bench_schema::bench_capnp;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

struct EchoImpl;

impl bench_capnp::echo::Server for EchoImpl {
    fn echo(
        self: capnp::capability::Rc<Self>,
        params: bench_capnp::echo::EchoParams,
        mut results: bench_capnp::echo::EchoResults,
    ) -> impl core::future::Future<Output = Result<(), capnp::Error>> + 'static {
        let Ok(req) = params.get().and_then(|p| p.get_req()) else {
            return Promise::err(capnp::Error::failed("missing req".to_owned()));
        };
        let id = req.get_id();
        let Ok(payload) = req.get_payload().and_then(|t| t.to_str().map_err(|e| capnp::Error::failed(e.to_string()))) else {
            return Promise::err(capnp::Error::failed("invalid payload".to_owned()));
        };
        let mut resp = results.get().init_resp();
        resp.set_id(id);
        resp.set_payload(payload);
        resp.set_ok(true);
        Promise::ok(())
    }
}

pub async fn run(config: &BenchConfig) -> Result<BenchResult, BoxError> {
    let config = config.clone();
    tokio::task::spawn_blocking(move || run_blocking(&config)).await.map_err(|e| Box::new(e) as BoxError)?
}

fn run_blocking(config: &BenchConfig) -> Result<BenchResult, BoxError> {
    let (addr_tx, addr_rx) = mpsc::channel::<SocketAddr>();
    let (stop_tx, stop_rx) = oneshot::channel::<()>();

    let server_thread = std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
            return;
        };
        let local = tokio::task::LocalSet::new();
        rt.block_on(local.run_until(async move {
            let Ok(listener) = TcpListener::bind("127.0.0.1:0").await else {
                return;
            };
            let Ok(addr) = listener.local_addr() else {
                return;
            };
            let _ = addr_tx.send(addr);
            let client: bench_capnp::echo::Client = capnp_rpc::new_client(EchoImpl);
            tokio::select! {
                _ = stop_rx => {}
                _ = async {
                    while let Ok((stream, _)) = listener.accept().await {
                        let _ = stream.set_nodelay(true);
                        let (reader, writer) = stream.compat().split();
                        let network = twoparty::VatNetwork::new(
                            reader,
                            writer,
                            rpc_twoparty_capnp::Side::Server,
                            Default::default(),
                        );
                        let rpc_system = RpcSystem::new(Box::new(network), Some(client.clone().client));
                        tokio::task::spawn_local(async move {
                            let _ = rpc_system.await;
                        });
                    }
                } => {}
            }
        }));
    });

    let addr = addr_rx.recv().map_err(|_| "capnp server failed to start")?;

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let local = tokio::task::LocalSet::new();
    let result = rt.block_on(local.run_until(async move {
        let payload = Arc::new(config.make_payload());
        let stream = TcpStream::connect(addr).await?;
        let _ = stream.set_nodelay(true);
        let (reader, writer) = stream.compat().split();
        let network = Box::new(twoparty::VatNetwork::new(reader, writer, rpc_twoparty_capnp::Side::Client, Default::default()));
        let mut rpc_system = RpcSystem::new(network, None);
        let client: bench_capnp::echo::Client = rpc_system.bootstrap(rpc_twoparty_capnp::Side::Server);
        tokio::task::spawn_local(async move {
            let _ = rpc_system.await;
        });

        for i in 0..config.warmup_requests {
            let mut req = client.echo_request();
            let mut r = req.get().init_req();
            r.set_id(i as u64);
            r.set_payload(payload.as_str());
            let _ = req.send().promise.await?;
        }

        let timer = Timer::start(config);
        let handles = (0..config.concurrency)
            .map(|worker| {
                let client = client.clone();
                let payload = Arc::clone(&payload);
                tokio::task::spawn_local(async move {
                    let mut samples = Samples::default();
                    let mut id = worker as u64;
                    while !timer.is_over() {
                        let started = Instant::now();
                        let mut req = client.echo_request();
                        let mut r = req.get().init_req();
                        r.set_id(id);
                        r.set_payload(payload.as_str());
                        id = id.wrapping_add(1);
                        let is_ok = match req.send().promise.await {
                            Ok(echo) => echo.get().and_then(|resp| resp.get_resp()).is_ok_and(|resp| resp.get_ok()),
                            Err(_) => false,
                        };
                        samples.record(started, is_ok);
                    }
                    samples
                })
            })
            .collect();
        Ok::<BenchResult, BoxError>(join(handles).await.summarize("capnp-rpc", timer.elapsed()))
    }));

    let _ = stop_tx.send(());
    let _ = server_thread.join();
    result
}
