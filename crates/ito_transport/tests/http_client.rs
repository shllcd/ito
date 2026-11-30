#![cfg(feature = "http")]

use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use http::header::{CONNECTION, CONTENT_TYPE};
use http::{HeaderValue, Response as HttpResponse, StatusCode};
use http_body_util::Full;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use ito_core::{Cx, MEDIA_TYPE_TYX, Request, Response, Service, Target};
use ito_transport::HttpClient;
use tokio::net::TcpListener;

const BODY: &[u8] = b"echo";

struct TestServer {
    addr: SocketAddr,
    connections: Arc<AtomicUsize>,
}

impl TestServer {
    async fn start(close_after_response: bool) -> Result<Self, Box<dyn Error>> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let connections = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&connections);

        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                counter.fetch_add(1, Ordering::SeqCst);
                let handler = service_fn(move |_| async move {
                    let mut response = HttpResponse::new(Full::new(Bytes::from_static(BODY)));
                    *response.status_mut() = StatusCode::OK;
                    response.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(MEDIA_TYPE_TYX));
                    if close_after_response {
                        response.headers_mut().insert(CONNECTION, HeaderValue::from_static("close"));
                    }
                    Ok::<_, std::convert::Infallible>(response)
                });
                tokio::spawn(async move {
                    let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), handler).await;
                });
            }
        });

        Ok(Self { addr, connections })
    }

    fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
}

async fn call(client: &HttpClient, cx: &mut Cx) -> Result<Response, Box<dyn Error>> {
    let request = Request {
        target: Target::service("bench.v1.Echo"),
        method: "Echo".to_owned(),
        method_id: None,
        meta: Default::default(),
        payload: Bytes::new(),
    };
    Ok(client.call(cx, request).await?)
}

#[tokio::test]
async fn reuses_one_connection_across_calls() -> Result<(), Box<dyn Error>> {
    let server = TestServer::start(false).await?;
    let client = HttpClient::new(server.addr);
    let mut cx = Cx::new();

    for _ in 0..3 {
        assert_eq!(call(&client, &mut cx).await?.payload, Bytes::from_static(BODY));
    }
    assert_eq!(server.connections(), 1);
    Ok(())
}

#[tokio::test]
async fn redials_after_the_peer_closed_the_kept_alive_connection() -> Result<(), Box<dyn Error>> {
    let server = TestServer::start(true).await?;
    let client = HttpClient::new(server.addr);
    let mut cx = Cx::new();

    for expected_connections in 1..=3 {
        assert_eq!(call(&client, &mut cx).await?.payload, Bytes::from_static(BODY));
        assert_eq!(server.connections(), expected_connections);
    }
    Ok(())
}
