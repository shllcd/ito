mod api {
    #![expect(dead_code, reason = "generated code exposes full client and server API")]
    include!(concat!(env!("OUT_DIR"), "/ito_gen.rs"));
}

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use api::{CreateNoteReq, GetNoteReq, ListNotesReq, Note, OpenSessionReq, Page, Visibility};
use api::{HealthClient, HealthServer, HealthService};
use api::{NotesClient, NotesServer, NotesService};
use api::{SessionServer, SessionService};
use ito::transport::{HttpClient, RetryLayer, TcpClient, TimeoutLayer, TraceLayer, serve_http, serve_tcp};
use ito::{App, BoxError, Capability, Cx, Pipeline, Plugin, Router, RpcError, Setup, Timestamp, Uuid};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct Store {
    notes: Arc<Mutex<BTreeMap<Uuid, Note<'static>>>>,
}

impl Store {
    fn insert(&self, req: CreateNoteReq<'_>) -> Note<'static> {
        let id = Uuid::now_v7();
        let created = Timestamp::now_utc();
        let body = Cow::Owned(req.body.into_owned());
        let tag = req.tag.map(|tag| Cow::Owned(tag.into_owned()));
        let note = Note { id, body, visibility: req.visibility, created, tag };
        let mut guard = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        guard.insert(note.id, note.clone());
        note
    }

    fn get(&self, id: Uuid) -> Option<Note<'static>> {
        let guard = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        guard.get(&id).cloned()
    }

    fn list(&self, limit: u32) -> Page<'static, Note<'static>> {
        let guard = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        let max = if limit == 0 { usize::MAX } else { limit as usize };
        let items: Vec<Note<'static>> = guard.values().take(max).cloned().collect();
        Page { items, next: None }
    }
}

struct StorePlugin;

impl Plugin for StorePlugin {
    fn name(&self) -> &'static str {
        "store"
    }

    async fn start(&mut self, setup: &mut Setup) -> Result<(), BoxError> {
        setup.provide(Store::default());
        Ok(())
    }
}

struct UserSession {
    user: String,
    store: Store,
}

impl SessionService for UserSession {
    async fn who_am_i(&self, _cx: &mut Cx, _req: ()) -> Result<Cow<'static, str>, RpcError> {
        Ok(Cow::Owned(self.user.clone()))
    }

    async fn create_note<'a>(&self, _cx: &mut Cx, mut req: CreateNoteReq<'a>) -> Result<Note<'a>, RpcError> {
        if req.body.trim().is_empty() {
            return Err(RpcError::invalid_argument("body cannot be empty"));
        }
        req.tag = Some(Cow::Owned(self.user.clone()));
        Ok(self.store.insert(req))
    }

    async fn list_notes(&self, _cx: &mut Cx, req: ListNotesReq) -> Result<Page<'static, Note<'static>>, RpcError> {
        Ok(self.store.list(req.limit))
    }
}

struct HealthHandler;

impl HealthService for HealthHandler {
    async fn ping(&self, _cx: &mut Cx, _req: ()) -> Result<Cow<'static, str>, RpcError> {
        Ok(Cow::Borrowed("pong"))
    }
}

#[derive(Clone)]
struct NotesHandler {
    store: Store,
}

impl NotesService for NotesHandler {
    async fn open_session(&self, _cx: &mut Cx, req: OpenSessionReq<'_>) -> Result<Capability, RpcError> {
        if req.user.trim().is_empty() {
            return Err(RpcError::invalid_argument("user cannot be empty"));
        }
        let session = UserSession { user: req.user.into_owned(), store: self.store.clone() };
        Ok(Capability::new(SessionServer::new(session)))
    }

    async fn create_note<'a>(&self, _cx: &mut Cx, req: CreateNoteReq<'a>) -> Result<Note<'a>, RpcError> {
        if req.body.trim().is_empty() {
            return Err(RpcError::invalid_argument("body cannot be empty"));
        }
        Ok(self.store.insert(req))
    }

    async fn get_note(&self, _cx: &mut Cx, req: GetNoteReq) -> Result<Note<'static>, RpcError> {
        self.store.get(req.id).ok_or_else(|| RpcError::not_found(format!("note {} not found", req.id)))
    }

    async fn list_notes(&self, _cx: &mut Cx, req: ListNotesReq) -> Result<Page<'static, Note<'static>>, RpcError> {
        Ok(self.store.list(req.limit))
    }
}

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    tracing_subscriber::fmt::init();

    let running = App::new("notes").plugin(StorePlugin).start().await?;
    let Some(store) = running.resource::<Store>().cloned() else {
        return Err(RpcError::internal("store resource missing").into());
    };

    let notes = NotesServer::new(NotesHandler { store });
    let health = HealthServer::new(HealthHandler);
    let router = Router::new().mount(notes).mount(health);
    let timeout = TimeoutLayer::new(Duration::from_secs(5));
    let server = Pipeline::new().layer(TraceLayer).layer(timeout).wrap(router);

    let tcp_listener = TcpListener::bind("127.0.0.1:0").await?;
    let tcp_addr = tcp_listener.local_addr()?;
    let http_listener = TcpListener::bind("127.0.0.1:0").await?;
    let http_addr = http_listener.local_addr()?;

    let tcp_svc = server.clone();
    let tcp_shutdown = running.shutdown().clone();
    running.tasks().spawn("tcp", async move {
        serve_tcp(tcp_listener, tcp_svc, tcp_shutdown).await?;
        Ok(())
    });

    let http_svc = server.clone();
    let http_shutdown = running.shutdown().clone();
    running.tasks().spawn("http", async move {
        serve_http(http_listener, http_svc, http_shutdown).await?;
        Ok(())
    });

    let inproc_client = NotesClient::new(server);
    let mut cx = Cx::new();
    let local_req = CreateNoteReq { body: Cow::Borrowed("hello from in-process tyx"), visibility: Visibility::Public, tag: None };
    let created = inproc_client.create_note(&mut cx, local_req).await?;
    tracing::info!(id = %created.id, "in-process tyx created note");

    let tcp_stack = wrap_client(TcpClient::connect(tcp_addr).await?);
    let tcp_client = NotesClient::new(tcp_stack.clone());
    let health_client = HealthClient::new(tcp_stack);

    let pong = health_client.ping(&mut cx, ()).await?;
    tracing::info!(reply = %pong, "router dispatched health.v1.Health over same tcp mux");

    let open_req = OpenSessionReq { user: Cow::Borrowed("alice") };
    let (open_waiter, pipelined_session) = tcp_client.open_session_pipelined(&mut cx, open_req)?;
    let who = pipelined_session.who_am_i(&mut cx, ()).await?;
    let pipe_req = CreateNoteReq { body: Cow::Borrowed("sent in 1-RTT pipelined over tcp"), visibility: Visibility::Private, tag: None };
    let alice_note = pipelined_session.create_note(&mut cx, pipe_req).await?;
    let _ = open_waiter.wait().await?;
    tracing::info!(user = %who, id = %alice_note.id, "1-RTT pipelined capability call succeeded");

    let fetched = tcp_client.get_note(&mut cx, GetNoteReq { id: created.id }).await?;
    tracing::info!(id = %fetched.id, body = %fetched.body, "multiplexed tcp tyx fetched note");

    let http_client = NotesClient::new(HttpClient::new(http_addr));
    let page = http_client.list_notes(&mut cx, ListNotesReq { limit: 10 }).await?;
    tracing::info!(count = page.items.len(), "http tyx listed generic Page<Note>");

    running.stop().await;
    Ok(())
}

fn wrap_client(tcp: TcpClient) -> impl ito::Pipeliner {
    let retry = RetryLayer::new(3, Duration::from_millis(10));
    let timeout = TimeoutLayer::new(Duration::from_secs(2));
    Pipeline::new().layer(timeout).layer(retry).wrap(tcp)
}
