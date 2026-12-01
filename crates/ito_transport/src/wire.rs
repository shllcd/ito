use std::collections::HashMap;
use std::io::IoSlice;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use bytes::Buf;
use bytes::{Bytes, BytesMut};
use ito_core::frame::{Frame, MAX_FRAME_BYTES, decode_request, decode_response, encode_request, encode_response};
use ito_core::{CapId, CapTable, Cx, PipelineWaiter, Pipeliner};
use ito_core::{Request, Response, RpcError, Service, Shutdown, Target};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot, watch};

type CapResult = Result<CapId, RpcError>;
const FRAME_BUF_CAPACITY: usize = 16 * 1024;
type PendingCapMap = Arc<Mutex<HashMap<u64, watch::Receiver<Option<CapResult>>>>>;
type ReplyRx = oneshot::Receiver<Result<Response, RpcError>>;
type PendingReplyMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Response, RpcError>>>>>;

pub async fn serve_tcp<S>(listener: TcpListener, service: S, shutdown: Shutdown) -> std::io::Result<()>
where
    S: Service<Cx, Request, Response = Response, Error = RpcError> + Clone + 'static,
{
    let service = Arc::new(service);
    loop {
        let accepted = tokio::select! {
            () = shutdown.wait() => return Ok(()),
            res = listener.accept() => res,
        };
        let (stream, _) = accepted?;
        let _ = stream.set_nodelay(true);
        let svc = Arc::clone(&service);
        let child = shutdown.clone();
        tokio::spawn(async move {
            let (reader, writer) = stream.into_split();
            handle_connection(reader, writer, svc, child).await;
        });
    }
}

pub async fn serve_uds<S>(listener: UnixListener, service: S, shutdown: Shutdown) -> std::io::Result<()>
where
    S: Service<Cx, Request, Response = Response, Error = RpcError> + Clone + 'static,
{
    let service = Arc::new(service);
    loop {
        let accepted = tokio::select! {
            () = shutdown.wait() => return Ok(()),
            res = listener.accept() => res,
        };
        let (stream, _) = accepted?;
        let svc = Arc::clone(&service);
        let child = shutdown.clone();
        tokio::spawn(async move {
            let (reader, writer) = stream.into_split();
            handle_connection(reader, writer, svc, child).await;
        });
    }
}

async fn handle_connection<R, W, S>(mut reader: R, writer: W, service: Arc<S>, shutdown: Shutdown)
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
    S: Service<Cx, Request, Response = Response, Error = RpcError> + 'static,
{
    let (write_tx, write_rx) = mpsc::unbounded_channel::<Frame>();
    tokio::spawn(writer_loop(writer, write_rx));

    let caps = CapTable::new();
    let pending_caps: PendingCapMap = Arc::new(Mutex::new(HashMap::new()));
    let mut buf = BytesMut::with_capacity(FRAME_BUF_CAPACITY);

    loop {
        let read = tokio::select! {
            () = shutdown.wait() => return,
            res = read_frame(&mut reader, &mut buf) => res,
        };
        let Ok(Some(frame)) = read else {
            return;
        };
        let Ok((call_id, request_id, req)) = decode_request(&frame) else {
            return;
        };

        let (cap_tx, cap_rx) = watch::channel(None);
        {
            let mut guard = pending_caps.lock().unwrap_or_else(PoisonError::into_inner);
            guard.insert(call_id, cap_rx);
        }

        let svc = Arc::clone(&service);
        let tx = write_tx.clone();
        let conn_caps = caps.clone();
        let conn_pending = Arc::clone(&pending_caps);

        tokio::spawn(async move {
            let result = dispatch_call(svc, conn_caps, conn_pending, request_id, req).await;
            let cap_outcome = match &result {
                Ok(res) => res.exported_cap.ok_or_else(missing_cap_error),
                Err(err) => Err(err.clone()),
            };
            let _ = cap_tx.send(Some(cap_outcome));
            let encoded = encode_response(call_id, result);
            let _ = tx.send(encoded);
        });
    }
}

async fn dispatch_call<S>(
    service: Arc<S>,
    caps: CapTable,
    pending_caps: PendingCapMap,
    request_id: ito_core::Uuid,
    mut req: Request,
) -> Result<Response, RpcError>
where
    S: Service<Cx, Request, Response = Response, Error = RpcError>,
{
    if let Target::Pipeline(parent_call_id) = req.target {
        let cap_id = resolve_pipeline_cap(&pending_caps, parent_call_id).await?;
        req.target = Target::Cap(cap_id);
    }
    let mut cx = Cx::new().with_request_id(request_id).with_caps(caps);
    *cx.meta_mut() = req.meta.clone();
    service.call(&mut cx, req).await
}

async fn resolve_pipeline_cap(pending_caps: &PendingCapMap, parent_call_id: u64) -> Result<CapId, RpcError> {
    let maybe_rx = {
        let guard = pending_caps.lock().unwrap_or_else(PoisonError::into_inner);
        guard.get(&parent_call_id).cloned()
    };
    let Some(mut rx) = maybe_rx else {
        return Err(RpcError::not_found(format!("unknown pipelined call {parent_call_id}")));
    };
    let waited = rx.wait_for(Option::is_some).await;
    let ready = waited.map_err(|_| RpcError::unavailable("pipelined parent call cancelled"))?;
    ready.as_ref().cloned().unwrap_or_else(|| Err(RpcError::internal("pipelined capability missing")))
}

async fn writer_loop<W: AsyncWrite + Unpin>(mut writer: W, mut rx: mpsc::UnboundedReceiver<Frame>) {
    while let Some(frame) = rx.recv().await {
        if write_frame(&mut writer, &frame).await.is_err() {
            return;
        }
    }
}

#[derive(Clone)]
pub struct MuxClient {
    next_id: Arc<AtomicU64>,
    write_tx: mpsc::UnboundedSender<Frame>,
    pending: PendingReplyMap,
}

impl std::fmt::Debug for MuxClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MuxClient").finish()
    }
}

impl MuxClient {
    fn from_split<R, W>(reader: R, writer: W) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (write_tx, write_rx) = mpsc::unbounded_channel::<Frame>();
        let pending: PendingReplyMap = Arc::new(Mutex::new(HashMap::new()));
        let reader_pending = Arc::clone(&pending);

        tokio::spawn(writer_loop(writer, write_rx));
        tokio::spawn(client_reader_loop(reader, reader_pending));

        Self { next_id: Arc::new(AtomicU64::new(1)), write_tx, pending }
    }

    fn enqueue(&self, cx: &Cx, req: &Request) -> Result<(u64, ReplyRx), RpcError> {
        let call_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let encoded = encode_request(call_id, cx.request_id(), req);
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            guard.insert(call_id, tx);
        }
        if self.write_tx.send(encoded).is_err() {
            let mut guard = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            guard.remove(&call_id);
            return Err(RpcError::unavailable("connection closed"));
        }
        Ok((call_id, rx))
    }
}

async fn client_reader_loop<R: AsyncRead + Unpin>(mut reader: R, pending: PendingReplyMap) {
    let mut buf = BytesMut::with_capacity(FRAME_BUF_CAPACITY);
    while let Ok(Some(frame)) = read_frame(&mut reader, &mut buf).await {
        let Ok((call_id, outcome)) = decode_response(&frame) else {
            break;
        };
        let sender = {
            let mut guard = pending.lock().unwrap_or_else(PoisonError::into_inner);
            guard.remove(&call_id)
        };
        if let Some(tx) = sender {
            let _ = tx.send(outcome);
        }
    }
    let mut guard = pending.lock().unwrap_or_else(PoisonError::into_inner);
    for (_, tx) in guard.drain() {
        let _ = tx.send(Err(RpcError::unavailable("connection closed")));
    }
}

impl Service<Cx, Request> for MuxClient {
    type Response = Response;
    type Error = RpcError;

    async fn call(&self, cx: &mut Cx, req: Request) -> Result<Self::Response, Self::Error> {
        let (_, rx) = self.enqueue(cx, &req)?;
        rx.await.unwrap_or_else(|_| Err(RpcError::unavailable("connection closed")))
    }
}

impl Pipeliner for MuxClient {
    fn start_pipeline(&self, cx: &mut Cx, req: Request) -> Result<(u64, PipelineWaiter), RpcError> {
        let (call_id, rx) = self.enqueue(cx, &req)?;
        Ok((call_id, PipelineWaiter::new(rx)))
    }
}

#[derive(Debug, Clone)]
pub struct TcpClient {
    mux: MuxClient,
}

impl TcpClient {
    pub async fn connect(addr: SocketAddr) -> Result<Self, RpcError> {
        let stream = TcpStream::connect(addr).await.map_err(|err| connect_err("tcp", err))?;
        let _ = stream.set_nodelay(true);
        let (reader, writer) = stream.into_split();
        Ok(Self { mux: MuxClient::from_split(reader, writer) })
    }
}

impl Service<Cx, Request> for TcpClient {
    type Response = Response;
    type Error = RpcError;

    async fn call(&self, cx: &mut Cx, req: Request) -> Result<Self::Response, Self::Error> {
        self.mux.call(cx, req).await
    }
}

impl Pipeliner for TcpClient {
    fn start_pipeline(&self, cx: &mut Cx, req: Request) -> Result<(u64, PipelineWaiter), RpcError> {
        self.mux.start_pipeline(cx, req)
    }
}

#[derive(Debug, Clone)]
pub struct UdsClient {
    mux: MuxClient,
}

impl UdsClient {
    pub async fn connect(path: impl AsRef<Path>) -> Result<Self, RpcError> {
        let stream = UnixStream::connect(path).await.map_err(|err| connect_err("uds", err))?;
        Ok(Self::from_stream(stream))
    }

    fn from_stream(stream: UnixStream) -> Self {
        let (reader, writer) = stream.into_split();
        Self { mux: MuxClient::from_split(reader, writer) }
    }
}

fn missing_cap_error() -> RpcError {
    RpcError::protocol("pipelined parent call returned no capability")
}

fn connect_err(kind: &str, error: std::io::Error) -> RpcError {
    RpcError::unavailable(format!("{kind} connect failed: {error}"))
}

impl Service<Cx, Request> for UdsClient {
    type Response = Response;
    type Error = RpcError;

    async fn call(&self, cx: &mut Cx, req: Request) -> Result<Self::Response, Self::Error> {
        self.mux.call(cx, req).await
    }
}

impl Pipeliner for UdsClient {
    fn start_pipeline(&self, cx: &mut Cx, req: Request) -> Result<(u64, PipelineWaiter), RpcError> {
        self.mux.start_pipeline(cx, req)
    }
}

async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, frame: &Frame) -> Result<(), RpcError> {
    let body = frame.len();
    if body > MAX_FRAME_BYTES {
        return Err(RpcError::protocol("frame exceeds maximum size"));
    }
    let len = u32::try_from(body).map_err(|_| RpcError::protocol("frame length overflow"))?;
    let len_bytes = len.to_be_bytes();
    let parts: [&[u8]; 3] = [&len_bytes, &frame.head, &frame.payload];
    let total: usize = parts.iter().map(|part| part.len()).sum();
    let mut written = 0;
    while written < total {
        let mut iov: [IoSlice<'_>; 3] = std::array::from_fn(|_| IoSlice::new(&[]));
        let mut count = 0;
        let mut skip = written;
        for part in parts {
            if skip >= part.len() {
                skip -= part.len();
                continue;
            }
            iov[count] = IoSlice::new(&part[skip..]);
            count += 1;
            skip = 0;
        }
        let wrote = writer.write_vectored(&iov[..count]).await.map_err(io_unavailable)?;
        if wrote == 0 {
            return Err(io_unavailable(std::io::Error::from(std::io::ErrorKind::WriteZero)));
        }
        written += wrote;
    }
    writer.flush().await.map_err(io_unavailable)?;
    Ok(())
}

async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R, buf: &mut BytesMut) -> Result<Option<Bytes>, RpcError> {
    while buf.len() < 4 {
        let read = reader.read_buf(buf).await.map_err(io_unavailable)?;
        if read == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(io_unavailable(std::io::Error::from(std::io::ErrorKind::UnexpectedEof)));
        }
    }
    let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(RpcError::protocol("frame exceeds maximum size"));
    }
    let total = 4 + len;
    buf.reserve(len);
    while buf.len() < total {
        let read = reader.read_buf(buf).await.map_err(io_unavailable)?;
        if read == 0 {
            return Err(io_unavailable(std::io::Error::from(std::io::ErrorKind::UnexpectedEof)));
        }
    }
    buf.advance(4);
    Ok(Some(buf.split_to(len).freeze()))
}

fn io_unavailable(error: std::io::Error) -> RpcError {
    RpcError::unavailable(format!("transport i/o failed: {error}"))
}
