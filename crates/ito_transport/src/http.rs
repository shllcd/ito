use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};

use bytes::{Bytes, BytesMut};
use http::header::{ACCEPT, CONTENT_TYPE, HeaderName, HeaderValue};
use http::{HeaderMap, Method, Request as HttpRequest, Response as HttpResponse, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::client::conn::http1 as client_http1;
use hyper::server::conn::http1 as server_http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use ito_core::{Cx, MEDIA_TYPE_TYX, Request, Response, RpcError, Service, Shutdown, Target, Uuid, decode, encode};
use tokio::net::{TcpListener, TcpStream};

const REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");

type Body = Full<Bytes>;
type HttpOut = Result<HttpResponse<Body>, Infallible>;
type Sender = client_http1::SendRequest<Body>;

const MAX_IDLE_CONNECTIONS: usize = 128;

pub async fn serve_http<S>(listener: TcpListener, service: S, shutdown: Shutdown) -> io::Result<()>
where
    S: Service<Cx, Request, Response = Response, Error = RpcError> + 'static,
{
    let service = Arc::new(service);
    loop {
        tokio::select! {
            () = shutdown.wait() => return Ok(()),
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let _ = stream.set_nodelay(true);
                spawn_http_connection(stream, Arc::clone(&service));
            }
        }
    }
}

fn spawn_http_connection<S>(stream: TcpStream, service: Arc<S>)
where
    S: Service<Cx, Request, Response = Response, Error = RpcError> + 'static,
{
    tokio::spawn(async move {
        let io = TokioIo::new(stream);
        let handler = service_fn(move |req| handle_http(Arc::clone(&service), req));
        if let Err(error) = server_http1::Builder::new().serve_connection(io, handler).await {
            tracing::debug!(%error, "http connection closed");
        }
    });
}

async fn handle_http<S>(service: Arc<S>, req: HttpRequest<Incoming>) -> HttpOut
where
    S: Service<Cx, Request, Response = Response, Error = RpcError>,
{
    let (parts, body) = req.into_parts();
    let request_id = extract_request_id(&parts.headers);
    if let Err(error) = check_media_type(&parts.headers, CONTENT_TYPE) {
        return Ok(error_response(request_id, &error));
    }
    if let Err(error) = check_media_type(&parts.headers, ACCEPT) {
        return Ok(error_response(request_id, &error));
    }

    if parts.method != Method::POST {
        let err = RpcError::protocol("RPC calls require POST");
        return Ok(error_response(request_id, &err));
    }
    let Some((rpc_service, rpc_method)) = split_rpc_path(parts.uri.path()) else {
        let err = RpcError::not_found("path must be /<service>/<method>");
        return Ok(error_response(request_id, &err));
    };
    let payload = match body_bytes(body).await {
        Ok(payload) => payload,
        Err(error) => return Ok(error_response(request_id, &RpcError::protocol(format!("read body: {error}")))),
    };

    let mut cx = Cx::new().with_request_id(request_id);
    copy_headers_to_meta(&parts.headers, &mut cx);
    let meta = cx.meta().clone();
    let target = Target::service(rpc_service);
    let method = rpc_method.to_owned();
    let frame = Request { target, method, method_id: None, meta, payload };

    match service.call(&mut cx, frame).await {
        Ok(res) => Ok(ok_response(request_id, res.payload)),
        Err(error) => Ok(error_response(request_id, &error)),
    }
}

fn extract_request_id(headers: &HeaderMap) -> Uuid {
    headers
        .get(&REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|raw| Uuid::parse_str(raw).ok())
        .unwrap_or_else(Uuid::now_v7)
}

fn check_media_type(headers: &HeaderMap, name: HeaderName) -> Result<(), RpcError> {
    let Some(raw) = headers.get(name).and_then(|value| value.to_str().ok()) else {
        return Ok(());
    };
    let media = raw.split(';').next().map(str::trim).unwrap_or_default();
    if media.is_empty() || media.eq_ignore_ascii_case(MEDIA_TYPE_TYX) || media == "*/*" {
        return Ok(());
    }
    Err(RpcError::unsupported_format(format!("unsupported media type `{media}`")))
}

fn copy_headers_to_meta(headers: &HeaderMap, cx: &mut Cx) {
    for (name, value) in headers {
        if let Ok(text) = value.to_str() {
            cx.meta_mut().insert(name.as_str().to_owned(), text.to_owned());
        }
    }
}

fn split_rpc_path(path: &str) -> Option<(&str, &str)> {
    let trimmed = path.strip_prefix('/')?;
    let (service, method) = trimmed.split_once('/')?;
    if service.is_empty() || method.is_empty() || method.contains('/') {
        return None;
    }
    Some((service, method))
}

fn ok_response(request_id: Uuid, payload: Bytes) -> HttpResponse<Body> {
    let mut response = HttpResponse::new(Full::new(payload));
    *response.status_mut() = StatusCode::OK;
    attach_headers(&mut response, request_id);
    response
}

fn error_response(request_id: Uuid, error: &RpcError) -> HttpResponse<Body> {
    let code = error.code.http_status();
    let status = StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = encode(error);
    let mut response = HttpResponse::new(Full::new(body));
    *response.status_mut() = status;
    attach_headers(&mut response, request_id);
    response
}

fn attach_headers(response: &mut HttpResponse<Body>, request_id: Uuid) {
    response.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(MEDIA_TYPE_TYX));
    let mut id_buf = [0u8; 36];
    let id_text: &str = request_id.hyphenated().encode_lower(&mut id_buf);
    if let Ok(value) = HeaderValue::from_str(id_text) {
        response.headers_mut().insert(REQUEST_ID_HEADER, value);
    }
}

#[derive(Debug, Clone)]
pub struct HttpClient {
    addr: SocketAddr,
    host: Bytes,
    idle: Arc<Mutex<Vec<Sender>>>,
}

impl HttpClient {
    #[must_use]
    pub fn new(addr: SocketAddr) -> Self {
        Self { addr, host: Bytes::from(addr.to_string()), idle: Arc::new(Mutex::new(Vec::new())) }
    }

    async fn acquire(&self) -> Result<Sender, RpcError> {
        if let Some(sender) = take_idle(&self.idle) {
            return Ok(sender);
        }
        self.connect().await
    }

    async fn connect(&self) -> Result<Sender, RpcError> {
        let stream = TcpStream::connect(self.addr).await.map_err(|err| net_err("connect", err))?;
        let _ = stream.set_nodelay(true);
        let io = TokioIo::new(stream);
        let (sender, conn) = client_http1::handshake(io).await.map_err(|err| net_err("http handshake", err))?;
        tokio::spawn(async move {
            if let Err(error) = conn.await {
                tracing::debug!(%error, "http client connection closed");
            }
        });
        Ok(sender)
    }
}

fn take_idle(idle: &Mutex<Vec<Sender>>) -> Option<Sender> {
    let mut idle = idle.lock().unwrap_or_else(PoisonError::into_inner);
    while let Some(sender) = idle.pop() {
        if !sender.is_closed() {
            return Some(sender);
        }
    }
    None
}

fn park_idle(idle: &Mutex<Vec<Sender>>, sender: Sender) {
    let mut idle = idle.lock().unwrap_or_else(PoisonError::into_inner);
    if idle.len() < MAX_IDLE_CONNECTIONS && !sender.is_closed() {
        idle.push(sender);
    }
}

impl Service<Cx, Request> for HttpClient {
    type Response = Response;
    type Error = RpcError;

    async fn call(&self, cx: &mut Cx, req: Request) -> Result<Self::Response, Self::Error> {
        let http_req = build_http_req(&self.host, cx.request_id(), req)?;
        let mut sender = self.acquire().await?;
        let outcome = send(&mut sender, http_req).await;
        park_idle(&self.idle, sender);
        outcome
    }
}

async fn send(sender: &mut Sender, http_req: HttpRequest<Body>) -> Result<Response, RpcError> {
    sender.ready().await.map_err(|err| net_err("http ready", err))?;
    let res = sender.send_request(http_req).await.map_err(|err| net_err("http send", err))?;
    read_http_res(res).await
}

fn build_http_req(host: &Bytes, req_id: Uuid, req: Request) -> Result<HttpRequest<Body>, RpcError> {
    let host = HeaderValue::from_maybe_shared(host.clone()).map_err(|err| RpcError::internal(format!("host header: {err}")))?;
    let Some(service_name) = req.target.service_name() else {
        return Err(RpcError::protocol("http transport does not support capability targets"));
    };
    let path = format!("/{service_name}/{}", req.method);
    let mut id_buf = [0u8; 36];
    let id_text: &str = req_id.hyphenated().encode_lower(&mut id_buf);
    let mut builder = HttpRequest::builder()
        .method(Method::POST)
        .uri(path)
        .header(http::header::HOST, host)
        .header(CONTENT_TYPE, MEDIA_TYPE_TYX)
        .header(ACCEPT, MEDIA_TYPE_TYX)
        .header(REQUEST_ID_HEADER, id_text);
    for (key, value) in &req.meta {
        builder = builder.header(key.as_str(), value.as_str());
    }
    let built = builder.body(Full::new(req.payload));
    built.map_err(|err| RpcError::internal(format!("build http request: {err}")))
}

async fn read_http_res(res: HttpResponse<Incoming>) -> Result<Response, RpcError> {
    let status = res.status();
    let body = body_bytes(res.into_body()).await.map_err(|err| net_err("read body", err))?;
    if status.is_success() {
        return Ok(Response { meta: Default::default(), payload: body, exported_cap: None });
    }
    let fallback_err = RpcError::internal(format!("HTTP {status}"));
    let err = decode::<RpcError>(&body).unwrap_or(fallback_err);
    Err(err)
}

async fn body_bytes(mut body: Incoming) -> Result<Bytes, hyper::Error> {
    let mut single: Option<Bytes> = None;
    let mut joined: Option<BytesMut> = None;
    while let Some(frame) = body.frame().await {
        let frame = frame?;
        let Ok(chunk) = frame.into_data() else { continue };
        if let Some(buf) = joined.as_mut() {
            buf.extend_from_slice(&chunk);
            continue;
        }
        match single.take() {
            None => single = Some(chunk),
            Some(head) => {
                let mut buf = BytesMut::with_capacity(head.len() + chunk.len());
                buf.extend_from_slice(&head);
                buf.extend_from_slice(&chunk);
                joined = Some(buf);
            }
        }
    }
    Ok(match (joined, single) {
        (Some(buf), _) => buf.freeze(),
        (None, Some(bytes)) => bytes,
        (None, None) => Bytes::new(),
    })
}

fn net_err(action: &str, error: impl std::fmt::Display) -> RpcError {
    RpcError::unavailable(format!("{action}: {error}"))
}
