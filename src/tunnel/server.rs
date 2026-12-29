mod access;
mod agents;
mod hosts;
mod keepalive;
mod network;
mod owner_terminal;
mod shares;
mod tools;
mod transfer;
mod wasmcp;

pub(crate) use tools::ToolsConfig;
pub(crate) use wasmcp::inspect_component;

use axum::{
    body::Body,
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, Version, header},
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use hyper::{server, service::service_fn, upgrade};
use hyper_util::rt::{TokioIo, TokioTimer};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use std::{
    collections::{BTreeMap, HashMap},
    convert::Infallible,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{DuplexStream, duplex},
    net::TcpListener,
    sync::{Notify, OwnedSemaphorePermit, Semaphore, oneshot},
    task::JoinSet,
    time::{Instant, timeout},
};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::server::create_response_with_body, protocol::Role},
};

use super::{
    Codec, IO_TIMEOUT, MCP_ROOT, PEER_TIMEOUT, PUBLISHER_ERROR, PUBLISHER_HEADER, PUBLISHERS_DIR,
    RELAY_HOST, RELAY_ORIGIN, SESSION_HEADER, USERS_DIR, WireStats, WireTap,
    auth::{Credentials, Scope},
    bridge_with_stats, compression,
    meter::{Meter, MeterConfig},
};
use crate::{
    Result,
    config::{Mount, Mounts, canonical_mount, valid_mount, valid_publisher},
    proxy::{Proxy, strip_hop_headers},
    sync::{MutexExt, RwLockExt},
};
use tokio_util::sync::CancellationToken;

const MAX_HTTPS_CONNECTIONS: usize = 8192;
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(50);
const DEFAULT_SHUTDOWN_DRAIN: Duration = Duration::from_secs(10);
const MAX_IDLE_CHANNELS_PER_PUBLISHER: usize = 32;
const ASSIGN_TIMEOUT: Duration = Duration::from_secs(5);
const AUTOMATIC_PREFIX: &str = "_auto-";
const MCP_SESSION_HEADER: &str = "mcp-session-id";
const ROOT_SESSION_PREFIX: &str = "ssmcp-";
const ROOT_SESSION_IDLE: Duration = Duration::from_secs(3600);
const PUBLISHER_RECONNECT_GRACE: Duration = Duration::from_secs(120);
const MAX_ROOT_SESSIONS: usize = 16_384;

#[derive(Clone)]
struct WorkloadClient(String);

#[derive(Clone)]
struct RootSession {
    publisher: HeaderValue,
    upstream_id: HeaderValue,
    last_request: Instant,
    keepalive: Arc<tokio::sync::Mutex<()>>,
    scope: Arc<hosts::RootScope>,
    disconnected_since: Option<Instant>,
}

struct Assignment {
    stream: DuplexStream,
    codec: Codec,
    wire: Option<WireTap>,
    started: Option<oneshot::Sender<bool>>,
}

#[derive(Default)]
struct Publisher {
    streaming: std::sync::atomic::AtomicBool,
    idle: Mutex<Vec<(oneshot::Sender<Assignment>, bool)>>,
    http: keepalive::Pool,
    // A connection's framing is fixed at START. Never reuse a file channel for RPC.
    transfers: keepalive::Pool,
    available: Notify,
    owner: Mutex<Option<(HeaderValue, usize)>>,
    owner_terminal: std::sync::OnceLock<Option<HeaderValue>>,
    terminal_meter_grant: Mutex<Option<owner_terminal::MeterPublisher>>,
}

struct Lease(Arc<Publisher>);

impl Drop for Lease {
    fn drop(&mut self) {
        let mut owner = self.0.owner.lock_unpoisoned();
        if let Some((_, channels)) = owner.as_mut() {
            *channels -= 1;
        }
    }
}

impl Publisher {
    fn connected(&self) -> bool {
        self.owner
            .lock_unpoisoned()
            .as_ref()
            .is_some_and(|(_, channels)| *channels > 0)
    }

    fn tunnel(&self) -> Option<HeaderValue> {
        self.owner
            .lock_unpoisoned()
            .as_ref()
            .map(|(id, _)| id.clone())
    }

    fn accepts(&self, session: &HeaderValue) -> bool {
        self.owner
            .lock_unpoisoned()
            .as_ref()
            .is_none_or(|(current, _)| current == session)
    }

    fn claim(self: &Arc<Self>, session: HeaderValue) -> Option<Lease> {
        let mut owner = self.owner.lock_unpoisoned();
        match owner.as_mut() {
            None => *owner = Some((session, 1)),
            Some((current, channels)) if *current == session => *channels += 1,
            Some(_) => return None,
        }
        Some(Lease(self.clone()))
    }

    #[cfg(test)]
    fn park(&self) -> Result<oneshot::Receiver<Assignment>> {
        self.park_with_ack(false)
    }

    fn park_channel(&self) -> Result<oneshot::Receiver<Assignment>> {
        self.park_with_ack(true)
    }

    fn park_with_ack(&self, confirm_start: bool) -> Result<oneshot::Receiver<Assignment>> {
        let (send, receive) = oneshot::channel();
        let mut idle = self.idle.lock_unpoisoned();
        idle.retain(|(sender, _)| !sender.is_closed());
        if idle.len() >= MAX_IDLE_CHANNELS_PER_PUBLISHER {
            return Err("idle tunnel pool full".into());
        }
        idle.push((send, confirm_start));
        self.available.notify_one();
        Ok(receive)
    }

    async fn give(&self, codec: Codec, wire: Option<WireTap>) -> Option<DuplexStream> {
        let deadline = tokio::time::Instant::now() + ASSIGN_TIMEOUT;
        loop {
            let next = self.idle.lock_unpoisoned().pop();
            if let Some((next, confirm_start)) = next {
                let (local, remote) = duplex(codec.capacity());
                let (started_tx, started_rx) = if confirm_start {
                    let (tx, rx) = oneshot::channel();
                    (Some(tx), Some(rx))
                } else {
                    (None, None)
                };
                let assignment = Assignment {
                    stream: remote,
                    codec,
                    wire: wire.clone(),
                    started: started_tx,
                };
                if next.send(assignment).is_err() {
                    continue;
                }
                match started_rx {
                    None => return Some(local),
                    Some(rx) => match tokio::time::timeout_at(deadline, rx).await {
                        Ok(Ok(true)) => return Some(local),
                        Ok(Ok(false)) | Ok(Err(_)) => continue,
                        Err(_) => return None,
                    },
                }
            } else if tokio::time::timeout_at(deadline, self.available.notified())
                .await
                .is_err()
            {
                return None;
            }
        }
    }
}

const DEFAULT_PUBLISHER: &str = "default";
type Publishers = BTreeMap<String, Weak<Publisher>>;

fn conflict(code: &'static str, message: &'static str) -> Response {
    (StatusCode::CONFLICT, [(PUBLISHER_ERROR, code)], message).into_response()
}

// Public aliases may select a device, but cannot expose its internal protocol.
fn internal_mount(path: &str) -> bool {
    let mut segments = path.split('/').skip(1);
    match segments.next() {
        Some("_") => true,
        Some("_users") => {
            let _ = segments.next();
            match segments.next() {
                Some("_") => true,
                Some(_) => segments.next() == Some("_"),
                None => false,
            }
        }
        _ => false,
    }
}

pub(super) struct Relay {
    pub(super) credentials: Credentials,
    meter: Option<Meter>,
    native_owner_terminal: bool,
    public_url: String,
    accounts: Mutex<BTreeMap<String, Publishers>>,
    publishers_changed: Notify,
    root_sessions: Mutex<HashMap<(String, HeaderValue), RootSession>>,
    root_scopes: hosts::RootScopes,
    empty_meta: Arc<Proxy>,
    access_sessions: access::AccessSessions,
    mailboxes: agents::Mailboxes,
    transfers: transfer::Transfers,
    networks: network::Networks,
    tools: Arc<tools::ToolRegistry>,
    draining: AtomicBool,
}

struct ServerMetrics {
    started_at: Instant,
    connections_accepted: AtomicU64,
    requests_total: AtomicU64,
    tls_reloads: AtomicU64,
    accept_errors: AtomicU64,
}

impl ServerMetrics {
    fn new() -> Self {
        Self {
            started_at: Instant::now(),
            connections_accepted: AtomicU64::new(0),
            requests_total: AtomicU64::new(0),
            tls_reloads: AtomicU64::new(0),
            accept_errors: AtomicU64::new(0),
        }
    }
}

fn load_tls_acceptor(cert: &Path, key: &Path) -> Result<TlsAcceptor> {
    let certs = CertificateDer::pem_file_iter(cert)?.collect::<std::result::Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file(key)?;
    let tls = ServerConfig::builder_with_provider(Arc::new(crate::tls_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    Ok(TlsAcceptor::from(Arc::new(tls)))
}

pub(crate) struct Server {
    address: SocketAddr,
    tls: Arc<RwLock<TlsAcceptor>>,
    tls_paths: Option<(PathBuf, PathBuf)>,
    relay: Arc<Relay>,
    metrics: Arc<ServerMetrics>,
}

impl Server {
    pub(crate) fn new(
        address: SocketAddr,
        cert: &Path,
        key: &Path,
        credentials: Credentials,
        meter: Option<MeterConfig>,
        public_url: Option<String>,
        transfer_policy: crate::daemon::TransferPolicy,
    ) -> Result<Self> {
        let meter = meter.map(Meter::new).transpose()?;
        let meter_url = meter.as_ref().and_then(Meter::public_url);
        if let (Some(server), Some(meter)) = (public_url.as_deref(), meter_url)
            && server != meter
        {
            return Err("server.public_url must match meter.public_url".into());
        }
        let public_url = public_url
            .or_else(|| meter_url.map(str::to_owned))
            .ok_or("set meter.public_url or server.public_url for OAuth")?;
        let origin: Uri = public_url.parse()?;
        let authority = origin
            .authority()
            .ok_or("public_url must have an HTTPS authority")?;
        if origin.scheme_str() != Some("https")
            || authority.as_str().contains('@')
            || authority.host().is_empty()
            || public_url != format!("https://{authority}")
        {
            return Err("public_url must be an HTTPS origin without a trailing slash".into());
        }
        let tls = load_tls_acceptor(cert, key)?;
        Ok(Self {
            address,
            tls: Arc::new(RwLock::new(tls)),
            tls_paths: Some((cert.to_path_buf(), key.to_path_buf())),
            metrics: Arc::new(ServerMetrics::new()),
            relay: Arc::new(Relay {
                credentials,
                meter,
                native_owner_terminal: false,
                public_url,
                accounts: Mutex::new(BTreeMap::new()),
                publishers_changed: Notify::new(),
                root_sessions: Mutex::new(HashMap::new()),
                root_scopes: hosts::RootScopes::default(),
                empty_meta: Proxy::empty_meta(),
                access_sessions: access::AccessSessions::default(),
                mailboxes: Default::default(),
                transfers: transfer::Transfers::new(transfer_policy),
                networks: crate::tunnel::server::network::Networks::default(),
                tools: Arc::new(tools::ToolRegistry::default()),
                draining: AtomicBool::new(false),
            }),
        })
    }

    pub(crate) fn with_native_owner_terminal(mut self, enabled: bool) -> Result<Self> {
        let relay = Arc::get_mut(&mut self.relay).ok_or("receiver configuration already active")?;
        if enabled && (relay.meter.is_some() || !matches!(relay.credentials, Credentials::OAuth(_)))
        {
            return Err(
                "native owner terminal requires explicit native OAuth configuration".into(),
            );
        }
        relay.native_owner_terminal = enabled;
        Ok(self)
    }

    pub(crate) fn with_tools(mut self, config: ToolsConfig) -> Result<Self> {
        let registry = tools::ToolRegistry::from_config(&config)?;
        let relay = Arc::get_mut(&mut self.relay).ok_or("receiver configuration already active")?;
        relay.tools = Arc::new(registry);
        Ok(self)
    }

    /// Reloads the TLS certificate and private key from disk without dropping
    /// active connections. Fails closed, keeping the previous certificate active
    /// if the new files cannot be read or validated.
    pub(crate) fn reload_tls(&self) -> Result<()> {
        let Some((cert, key)) = &self.tls_paths else {
            return Err("TLS reload requires file-backed certificate paths".into());
        };
        let acceptor = load_tls_acceptor(cert, key)?;
        *self.tls.write_unpoisoned() = acceptor;
        let reloads = self.metrics.tls_reloads.fetch_add(1, Ordering::Relaxed) + 1;
        eprintln!("ssmcpd: reloaded TLS certificate (reloads={reloads})");
        Ok(())
    }

    #[allow(dead_code)]
    pub(crate) async fn run(self) -> Result<()> {
        self.run_until_shutdown(std::future::pending(), DEFAULT_SHUTDOWN_DRAIN)
            .await
    }

    pub(crate) async fn run_until_shutdown<F>(
        self,
        shutdown: F,
        drain_timeout: Duration,
    ) -> Result<()>
    where
        F: std::future::Future<Output = Result<()>>,
    {
        let listener = TcpListener::bind(self.address).await?;
        eprintln!("ssmcpd HTTPS on {}", listener.local_addr()?);
        let shutdown_token = CancellationToken::new();
        reap_relay_state(Arc::downgrade(&self.relay), shutdown_token.child_token());
        let limit = Arc::new(Semaphore::new(MAX_HTTPS_CONNECTIONS));
        let mut connections = JoinSet::new();
        #[cfg(unix)]
        let mut hangup =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()).ok();
        tokio::pin!(shutdown);
        let shutdown_result = loop {
            #[cfg(unix)]
            let sighup_recv = async {
                match hangup.as_mut() {
                    Some(signal) => signal.recv().await,
                    None => std::future::pending().await,
                }
            };
            #[cfg(not(unix))]
            let sighup_recv = std::future::pending::<Option<()>>();

            tokio::select! {
                result = &mut shutdown => {
                    break result;
                }
                Some(()) = sighup_recv => {
                    if let Err(error) = self.reload_tls() {
                        eprintln!("ssmcpd: TLS reload failed (keeping existing certificate): {error}");
                    }
                }
                accepted = listener.accept() => {
                    let (stream, _) = match accepted {
                        Ok(accepted) => accepted,
                        Err(error) => {
                            self.metrics.accept_errors.fetch_add(1, Ordering::Relaxed);
                            eprintln!("ssmcpd: accept error: {error}");
                            tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                            continue;
                        }
                    };
                    self.metrics.connections_accepted.fetch_add(1, Ordering::Relaxed);
                    let _ = stream.set_nodelay(true);
                    if let Ok(permit) = limit.clone().try_acquire_owned() {
                        let tls = self.tls.read_unpoisoned().clone();
                        let (relay, metrics, conn_shutdown) = (
                            self.relay.clone(),
                            self.metrics.clone(),
                            shutdown_token.child_token(),
                        );
                        connections.spawn(async move {
                            let permit = Arc::new(permit);
                            let stream = tokio::select! {
                                accepted = timeout(IO_TIMEOUT, tls.accept(stream)) => accepted??,
                                () = conn_shutdown.cancelled() => return Ok(()),
                            };
                            let service = service_fn(move |request| {
                                let relay = relay.clone();
                                let permit = permit.clone();
                                let metrics = metrics.clone();
                                async move {
                                    metrics.requests_total.fetch_add(1, Ordering::Relaxed);
                                    let reply = relay.route(request.map(Body::new), permit).await;
                                    Ok::<_, Infallible>(reply)
                                }
                            });
                            let conn = server::conn::http1::Builder::new()
                                .timer(TokioTimer::new())
                                .header_read_timeout(IO_TIMEOUT)
                                .serve_connection(TokioIo::new(stream), service)
                                .with_upgrades();
                            tokio::pin!(conn);
                            tokio::select! {
                                result = &mut conn => result?,
                                () = conn_shutdown.cancelled() => {
                                    conn.as_mut().graceful_shutdown();
                                    conn.await?;
                                }
                            }
                            Ok::<_, crate::Error>(())
                        });
                    }
                }
                Some(result) = connections.join_next() => {
                    log_connection_join(result);
                }
            }
        };

        self.relay.draining.store(true, Ordering::Release);
        drop(listener);
        shutdown_token.cancel();

        let active = connections.len();
        if active > 0 {
            eprintln!("ssmcpd: draining {active} active connection(s)...");
            let drain = async {
                while let Some(result) = connections.join_next().await {
                    log_connection_join(result);
                }
            };
            if timeout(drain_timeout, drain).await.is_err() {
                let remaining = connections.len();
                eprintln!(
                    "ssmcpd: drain timeout ({}s) reached; aborting {remaining} remaining connection(s)",
                    drain_timeout.as_secs()
                );
                connections.abort_all();
                while let Some(result) = connections.join_next().await {
                    log_connection_join(result);
                }
            }
        }
        eprintln!(
            "ssmcpd: shutdown complete (uptime_secs={}, connections_accepted={}, requests_total={}, tls_reloads={}, accept_errors={})",
            self.metrics.started_at.elapsed().as_secs(),
            self.metrics.connections_accepted.load(Ordering::Relaxed),
            self.metrics.requests_total.load(Ordering::Relaxed),
            self.metrics.tls_reloads.load(Ordering::Relaxed),
            self.metrics.accept_errors.load(Ordering::Relaxed),
        );
        shutdown_result
    }
}

fn log_connection_join(result: std::result::Result<Result<()>, tokio::task::JoinError>) {
    // Invalid TLS handshakes and peer disconnects are ordinary network events,
    // but an isolated task panic must be logged without bringing down ssmcpd.
    if let Err(error) = result
        && error.is_panic()
    {
        eprintln!("ssmcpd: connection task panicked: {error}");
    }
}

fn reap_relay_state(relay: Weak<Relay>, shutdown: CancellationToken) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(60));
        loop {
            tokio::select! {
                () = shutdown.cancelled() => break,
                _ = timer.tick() => {}
            }
            let Some(relay) = relay.upgrade() else {
                break;
            };
            {
                let mut sessions = relay.root_sessions.lock_unpoisoned();
                sessions.retain(|_, entry| entry.last_request.elapsed() < ROOT_SESSION_IDLE);
                if sessions.capacity() > sessions.len().saturating_mul(2) + 64 {
                    sessions.shrink_to_fit();
                }
            }
            {
                let mut accounts = relay.accounts.lock_unpoisoned();
                accounts.retain(|_, publishers| {
                    publishers.retain(|_, weak| weak.strong_count() > 0);
                    !publishers.is_empty()
                });
            }
            relay.root_scopes.reap();
        }
    });
}

impl Relay {
    fn resource(&self, path: &str) -> String {
        format!("{}{path}", self.public_url)
    }

    fn challenge(&self, path: &str, scope: Scope) -> Response {
        if matches!(self.credentials, Credentials::Lan(_)) {
            return (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Bearer")],
            )
                .into_response();
        }
        let challenge = HeaderValue::from_str(&format!(
            "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource{path}\", scope=\"{}\"",
            self.public_url, scope.name(),
        )).unwrap_or_else(|_| HeaderValue::from_static("Bearer"));
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, challenge)],
        )
            .into_response()
    }

    async fn route(
        self: &Arc<Self>,
        mut request: Request,
        permit: Arc<OwnedSemaphorePermit>,
    ) -> Response {
        let path = request.uri().path();
        if path == super::owner_terminal::PUBLIC {
            return self.owner_terminal_request(request).await;
        }
        if path.starts_with(crate::network::PUBLIC) {
            return self.network_stream(request).await;
        }
        if path.starts_with(shares::PREFIX) {
            return self.share_response(request).await;
        }
        if transfer::is_public_path(path) {
            return self.serve_transfer(request).await;
        }
        if path == "/healthz" && request.method() == Method::GET {
            return "ok\n".into_response();
        }
        if path == "/readyz" && request.method() == Method::GET {
            return if self.draining.load(Ordering::Acquire) {
                (StatusCode::SERVICE_UNAVAILABLE, "draining\n").into_response()
            } else {
                (StatusCode::OK, "ready\n").into_response()
            };
        }
        if path == "/tunnel" {
            if self.draining.load(Ordering::Acquire) {
                return (StatusCode::SERVICE_UNAVAILABLE, "relay is shutting down").into_response();
            }
            return self.upgrade(&mut request, None, permit).await;
        }
        if let Some(username) = path.strip_prefix("/tunnel/").map(str::to_owned) {
            if self.draining.load(Ordering::Acquire) {
                return (StatusCode::SERVICE_UNAVAILABLE, "relay is shutting down").into_response();
            }
            return self.upgrade(&mut request, Some(&username), permit).await;
        }
        let Some(path) = path.strip_prefix(MCP_ROOT) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let mount = match canonical_mount(path) {
            "" | "/" => "/",
            path if valid_mount(path) => path,
            _ => return StatusCode::NOT_FOUND.into_response(),
        };
        if internal_mount(mount) {
            return StatusCode::NOT_FOUND.into_response();
        }
        if !same_origin(request.headers()) {
            return StatusCode::FORBIDDEN.into_response();
        }
        let mcp_path = super::endpoint(mount);
        let resource = self.resource(&mcp_path);
        let Some(identity) = self
            .credentials
            .bearer(request.headers(), Scope::Mcp, &resource)
        else {
            return self.challenge(&mcp_path, Scope::Mcp);
        };
        // Workload tokens require Meter's live policy and revocation checks.
        if identity.is_workload() && self.meter.is_none() {
            return self.challenge(&mcp_path, Scope::Mcp);
        }
        let inspect_identity = request.method() == Method::HEAD
            && request.uri().path() == MCP_ROOT
            && request.uri().query().is_none();
        if !inspect_identity
            && !matches!(
                *request.method(),
                Method::GET | Method::POST | Method::DELETE
            )
        {
            return (
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::ALLOW, "GET, POST, DELETE")],
            )
                .into_response();
        }
        let target = request
            .uri()
            .query()
            .map_or_else(|| mount.to_owned(), |query| format!("{mount}?{query}"));
        let workload = identity.is_workload();
        // Only an authenticated human OAuth account may obtain or pin an identity.
        // The fingerprint is scoped to this relay's root MCP resource and secret,
        // not to a caller-provided account name. No identity is returned on failure.
        let expected = request.headers().get_all(super::ACCOUNT_IDENTITY_HEADER);
        let expected_count = expected.iter().count();
        let fingerprint = if inspect_identity || expected_count != 0 {
            if mcp_path != MCP_ROOT {
                return StatusCode::FORBIDDEN.into_response();
            }
            let Some(value) = self.credentials.account_fingerprint(&identity, &resource) else {
                return StatusCode::FORBIDDEN.into_response();
            };
            if expected_count > 1
                || expected
                    .iter()
                    .next()
                    .is_some_and(|pin| pin.as_bytes() != value.as_bytes())
            {
                return StatusCode::FORBIDDEN.into_response();
            }
            Some(value)
        } else {
            None
        };
        let key = identity.key();
        request
            .extensions_mut()
            .insert(transfer::Audience(resource));
        let Ok(uri) = target.parse::<Uri>() else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        *request.uri_mut() = uri;
        let billing = self
            .meter
            .as_ref()
            .zip(request.headers().get(header::AUTHORIZATION))
            .map(|(meter, bearer)| (meter, bearer.clone()));
        if let Some((meter, bearer)) = &billing {
            match meter.authenticate(bearer).await {
                Ok(Some(client)) if workload => {
                    request.extensions_mut().insert(WorkloadClient(client));
                }
                Ok(None) if workload => return StatusCode::UNAUTHORIZED.into_response(),
                Ok(_) => {}
                Err(status) => return status.into_response(),
            }
        }
        if inspect_identity {
            return (
                StatusCode::NO_CONTENT,
                [
                    (
                        super::ACCOUNT_IDENTITY_HEADER,
                        fingerprint.expect("authenticated fingerprint"),
                    ),
                    (header::CACHE_CONTROL.as_str(), "no-store".to_owned()),
                ],
            )
                .into_response();
        }
        // A pin is a relay-only assertion, never forward it to a publisher.
        request.headers_mut().remove(super::ACCOUNT_IDENTITY_HEADER);
        let closing = (request.method() == Method::DELETE)
            .then(|| request.headers().get(MCP_SESSION_HEADER).cloned())
            .flatten();
        let response = if self.meter.is_some() {
            self.access_forward(&key, request, billing).await
        } else {
            self.forward(&key, request, billing).await
        };
        if response.status().is_success()
            && let Some(session) = closing.as_ref().and_then(|id| id.to_str().ok())
        {
            self.mailboxes.close(&key, session);
        }
        response
    }

    async fn upgrade(
        &self,
        request: &mut Request,
        username: Option<&str>,
        permit: Arc<OwnedSemaphorePermit>,
    ) -> Response {
        if request.headers().contains_key(header::ORIGIN)
            || request.uri().query().is_some()
            || username.is_some_and(|u| !crate::config::valid_name(u) || u.len() > 64)
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let path = request.uri().path();
        let resource = self.resource(path);
        let Some(identity) = self
            .credentials
            .bearer(request.headers(), Scope::Publish, &resource)
        else {
            return self.challenge(path, Scope::Publish);
        };
        let key = identity.key();
        if let Some(meter) = &self.meter {
            let bearer = request
                .headers()
                .get(header::AUTHORIZATION)
                .expect("verified bearer");
            let check = match username {
                Some(username) => meter.authorize_name(bearer, username).await,
                None => meter.authenticate(bearer).await.map(|_| ()),
            };
            if let Err(status) = check {
                return status.into_response();
            }
        } else if let Some(username) = username {
            if !identity.matches_name(username) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
        } else if identity.is_workload() {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let mut names = request.headers().get_all(PUBLISHER_HEADER).iter();
        let requested = match names.next() {
            None => None,
            Some(value) => match value.to_str() {
                Ok(name) if valid_publisher(name) && names.next().is_none() => Some(name),
                _ => {
                    return (StatusCode::BAD_REQUEST, "invalid SSMCP publisher name")
                        .into_response();
                }
            },
        };
        let Ok(mut reply) = create_response_with_body(request, Body::empty) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let mut sessions = request.headers().get_all(SESSION_HEADER).iter();
        let Some(session) = sessions.next().filter(|session| {
            session.len() == 32 && session.as_bytes().iter().all(u8::is_ascii_hexdigit)
        }) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        if sessions.next().is_some() {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let terminal_offer = (self.owner_terminal_enabled()
            && matches!(identity, super::auth::Account::OAuth(_)))
        .then(|| super::owner_terminal::offer(request.headers()))
        .flatten();
        let terminal_meter_grant = match (self.meter.as_ref(), terminal_offer) {
            (Some(meter), Some(_)) if meter.owner_terminal_enabled() => {
                let mut bearer = request
                    .headers()
                    .get(header::AUTHORIZATION)
                    .expect("verified publisher OAuth bearer")
                    .clone();
                bearer.set_sensitive(true);
                if let Err(status) = meter.terminal_publication(&bearer, &resource).await {
                    return status.into_response();
                }
                Some(owner_terminal::MeterPublisher {
                    bearer,
                    resource,
                    session: session.clone(),
                })
            }
            _ => None,
        };
        let fingerprint = ring::digest::digest(&ring::digest::SHA256, session.as_bytes());
        let automatic = format!(
            "{AUTOMATIC_PREFIX}{}",
            data_encoding::HEXLOWER.encode(&fingerprint.as_ref()[..16])
        );
        let (lease, name) = {
            let mut accounts = self.accounts.lock_unpoisoned();
            accounts.retain(|_, publishers| {
                publishers.retain(|_, peer| peer.strong_count() > 0);
                !publishers.is_empty()
            });
            let publishers = accounts.entry(key).or_default();
            let name = requested.unwrap_or_else(|| {
                if publishers
                    .get(&automatic)
                    .and_then(Weak::upgrade)
                    .is_some_and(|peer| peer.connected())
                    || publishers
                        .get(DEFAULT_PUBLISHER)
                        .and_then(Weak::upgrade)
                        .is_some_and(|peer| peer.connected() && !peer.accepts(session))
                {
                    &automatic
                } else {
                    DEFAULT_PUBLISHER
                }
            });
            let publisher = publishers
                .get(name)
                .and_then(Weak::upgrade)
                .filter(|peer| peer.connected() || peer.accepts(session))
                .unwrap_or_else(|| {
                    let publisher = Arc::new(Publisher::default());
                    publishers.insert(name.to_owned(), Arc::downgrade(&publisher));
                    publisher
                });
            let owner_terminal =
                terminal_offer.filter(|_| self.meter.is_none() || terminal_meter_grant.is_some());
            let Some(lease) = publisher.claim(session.clone()) else {
                return conflict(
                    "name-in-use",
                    "another connection is already publishing under this name",
                );
            };
            // All channels belonging to this exact publisher process must
            // agree. An older relay never acknowledges the capability.
            let capability = publisher.owner_terminal.get_or_init(|| {
                owner_terminal.cloned().map(|mut proof| {
                    proof.set_sensitive(true);
                    proof
                })
            });
            if capability.as_ref() != owner_terminal {
                return StatusCode::CONFLICT.into_response();
            }
            if owner_terminal.is_some() {
                if let Some(grant) = terminal_meter_grant {
                    *publisher.terminal_meter_grant.lock_unpoisoned() = Some(grant);
                }
                reply
                    .headers_mut()
                    .insert(super::owner_terminal::OFFER, HeaderValue::from_static("v1"));
            }
            (lease, name)
        };
        if name != DEFAULT_PUBLISHER {
            reply.headers_mut().insert(
                PUBLISHER_HEADER,
                HeaderValue::from_str(name).expect("validated publisher name"),
            );
        }
        let name = name.to_owned();
        if request
            .headers()
            .get("x-ssmcp-stream-sha256")
            .is_some_and(|v| v == "v1")
        {
            lease
                .0
                .streaming
                .store(true, std::sync::atomic::Ordering::Release);
        }
        let lz4 = request
            .headers()
            .get(compression::HEADER)
            .is_some_and(|value| value == compression::OFFER);
        let allow_64k = request
            .headers()
            .get(compression::FRAME_SIZE_HEADER)
            .is_some_and(|value| value == compression::FRAME_SIZE_64K);
        let upgraded = upgrade::on(request);
        self.publishers_changed.notify_waiters();
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(error) = serve_channel(upgraded, lease, lz4, allow_64k).await {
                eprintln!("ssmcp publisher {name}: {error}");
            }
        });
        reply
    }

    async fn wait_for_publisher_matching(
        &self,
        key: &str,
        find: impl Fn(&BTreeMap<String, Weak<Publisher>>) -> Option<Arc<Publisher>>,
    ) -> Option<Arc<Publisher>> {
        timeout(ASSIGN_TIMEOUT, async {
            loop {
                let changed = self.publishers_changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                let publisher = self.accounts.lock_unpoisoned().get(key).and_then(&find);
                if let Some(publisher) = publisher {
                    return publisher;
                }
                changed.await;
            }
        })
        .await
        .ok()
    }

    async fn wait_for_publisher(&self, key: &str, tunnel: &HeaderValue) -> Option<Arc<Publisher>> {
        self.wait_for_publisher_matching(key, |publishers| {
            publishers
                .values()
                .filter_map(Weak::upgrade)
                .find(|peer| peer.connected() && peer.accepts(tunnel))
        })
        .await
    }

    #[cfg(test)]
    pub(super) fn test_relay(public_url: &str, secret: &[u8]) -> Arc<Self> {
        Arc::new(Self {
            credentials: Credentials::OAuth(ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret)),
            meter: None,
            native_owner_terminal: false,
            public_url: public_url.to_owned(),
            accounts: Default::default(),
            publishers_changed: Default::default(),
            root_sessions: Default::default(),
            root_scopes: Default::default(),
            empty_meta: crate::proxy::Proxy::empty_meta(),
            access_sessions: Default::default(),
            mailboxes: Default::default(),
            transfers: transfer::Transfers::default(),
            networks: network::Networks::default(),
            tools: Arc::new(tools::ToolRegistry::default()),
            draining: AtomicBool::new(false),
        })
    }

    async fn forward(
        self: &Arc<Self>,
        key: &str,
        mut request: Request,
        billing: Option<(&Meter, HeaderValue)>,
    ) -> Response {
        let root = request.uri().path() == "/";
        if !root {
            return StatusCode::NOT_FOUND.into_response();
        }
        use crate::proxy::mcp;
        let mut file_call = None;
        let mut mail = None;
        let mut device_list = None;
        let mut terminal = None;
        if request.method() == Method::POST {
            let (mut parts, body) = request.into_parts();
            let mut bytes = match axum::body::to_bytes(body, 8 * 1024 * 1024).await {
                Ok(bytes) => bytes,
                Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
            };
            let mut message: serde_json::Value = match serde_json::from_slice(&bytes) {
                Ok(value) => value,
                Err(_) => return StatusCode::BAD_REQUEST.into_response(),
            };
            match mcp::modern_relay(&parts.headers, &message) {
                Err(response) => return *response,
                Ok(true) if message["method"] != "tools/call" => {
                    let result = if message["method"] == "server/discover" {
                        mcp::discover()
                    } else {
                        self.tools.list(true, None)
                    };
                    return public_response(mcp::success(&message, result), billing).await;
                }
                _ => {}
            }
            let allowed = message["jsonrpc"] == "2.0"
                && match message["method"].as_str() {
                    Some("initialize" | "ping" | "tools/list" | "notifications/initialized") => {
                        true
                    }
                    Some("tools/call") => message["params"]["name"]
                        .as_str()
                        .is_some_and(|name| self.tools.handles(name)),
                    _ => false,
                };
            if !allowed {
                return crate::proxy::mcp::reply(
                    Ok(Some(
                        serde_json::json!({"jsonrpc":"2.0","id":message["id"],"error":{"code":-32601,"message":"unknown relay tool"}}),
                    )),
                    None,
                );
            }
            // A publisher must not discard entries needed for virtual mounts,
            // path qualification, or subsequent stages of a pipeline.
            terminal = mcp::terminal::Format::requested(&message);
            let original_len = bytes.len();
            let mut changed = false;
            if message["method"] == "tools/call"
                && mcp::request_id(&message).is_ok_and(|id| id.is_some())
            {
                let id = parts
                    .headers
                    .get(MCP_SESSION_HEADER)
                    .and_then(|v| v.to_str().ok());
                let (input, scrubbed) = agents::Input::extract(&mut message, id);
                mail = Some((
                    input,
                    message["id"].clone(),
                    message["params"]["_meta"][mcp::VERSION_KEY] == mcp::MODERN,
                ));
                changed = scrubbed;
            }
            if terminal.is_some()
                && let Some(meta) = message["params"]["_meta"].as_object_mut()
            {
                meta.remove(mcp::terminal::KEY);
                changed = true;
            }
            if changed {
                parts.headers.remove(header::CONTENT_LENGTH);
                bytes = message.to_string().into();
            }
            // A platform file reference belongs to the receiver. Keep it out
            // of the publisher forwarding path, even for an invalid session.
            if message["method"] == "tools/call"
                && message["params"]["name"].as_str().is_some_and(|name| {
                    self.tools.resolve(name) == Some(tools::ToolId::ReceiveFile)
                })
            {
                if original_len > hosts::SHELL_LIMIT {
                    return StatusCode::PAYLOAD_TOO_LARGE.into_response();
                }
                if !mcp::request_id(&message).is_ok_and(|id| id.is_some()) {
                    return StatusCode::BAD_REQUEST.into_response();
                }
                file_call = Some(message);
            } else if let Some(program) =
                hosts::device_program(&parts.headers, &message, original_len, &self.tools)
            {
                device_list = Some((message, program));
            }
            request = Request::from_parts(parts, Body::from(bytes));
        }

        let session_key = request
            .headers()
            .get(MCP_SESSION_HEADER)
            .filter(|_| root)
            .map(|id| (key.to_owned(), id.clone()));
        let bound_session = session_key.as_ref().and_then(|key| {
            let mut sessions = self.root_sessions.lock_unpoisoned();
            let session = sessions.get_mut(key)?;
            if session.last_request.elapsed() >= ROOT_SESSION_IDLE {
                sessions.remove(key);
                return None;
            }
            session.last_request = Instant::now();
            Some(session.clone())
        });
        if bound_session.is_none()
            && session_key
                .as_ref()
                .is_some_and(|(_, id)| id.as_bytes().starts_with(ROOT_SESSION_PREFIX.as_bytes()))
        {
            return StatusCode::NOT_FOUND.into_response();
        }
        // Serialize ordinary and qualified requests against the same saved
        // shell scopes. Keepalive has a separate lock so long calls still renew.
        let root_guard = if let Some(session) = &bound_session {
            match self.guard_root_request(key, session, &mut request).await {
                Ok(guard) => Some(guard),
                Err(response) => return *response,
            }
        } else {
            None
        };
        let restricted = bound_session
            .as_ref()
            .is_some_and(|session| session.scope.restricted());
        let mut pending = None;
        if let Some((input, id, modern)) = mail
            && (modern
                || (request.headers().get_all(MCP_SESSION_HEADER).iter().count() == 1
                    && (bound_session.is_some()
                        || self
                            .empty_meta
                            .touch_meta_session(key, "/", request.headers()))))
        {
            let confined = restricted
                || root_guard
                    .as_ref()
                    .is_some_and(|guard| guard.active.restricted());
            match self.mailboxes.begin(key, input, confined) {
                agents::Dispatch::Forward(batch) => {
                    if let Some(check) = batch.as_ref().and_then(|b| b.check.clone()) {
                        request.extensions_mut().insert(check);
                    }
                    pending = batch;
                }
                agents::Dispatch::Reply(result) => {
                    let mut rpc = serde_json::json!({"id":id,"method":"tools/call"});
                    if modern {
                        rpc["params"]["_meta"][mcp::VERSION_KEY] = serde_json::json!(mcp::MODERN);
                    }
                    return public_response(mcp::success(&rpc, result), billing).await;
                }
            }
        }
        if let Some(mut rpc) = file_call {
            let headers = request.headers();
            let modern = headers
                .get(mcp::PROTOCOL_HEADER)
                .is_some_and(|v| v == mcp::MODERN);
            if !modern {
                if !mcp::valid_protocol_header(headers)
                    || headers.get_all(MCP_SESSION_HEADER).iter().count() != 1
                {
                    return StatusCode::BAD_REQUEST.into_response();
                }
                if bound_session.is_none() && !self.empty_meta.has_meta_session(key, headers) {
                    return StatusCode::NOT_FOUND.into_response();
                }
            }
            let result = if restricted {
                hosts::tool_error(
                    "receive_file requires the authenticated account root MCP endpoint",
                )
            } else if let (Some(audience), Some(bearer)) = (
                request.extensions().get::<transfer::Audience>(),
                headers.get(header::AUTHORIZATION),
            ) {
                self.receive_file(key, bearer, &audience.0, rpc["params"]["arguments"].take())
                    .await
            } else {
                hosts::tool_error("Transfer authentication context unavailable")
            };
            let mut result = result;
            if let Some(batch) = pending {
                batch.deliver(&self.mailboxes, key, &mut result);
            }
            return public_response(mcp::success(&rpc, result), billing).await;
        }
        if !restricted && let Some((mut rpc, mut program)) = device_list {
            // Hold the original scope guard across the whole list. Every stage
            // goes through normal per-device dispatch and accounting exactly once.
            let (mut parts, _) = request.into_parts();
            parts.headers.remove(header::CONTENT_LENGTH);
            let result = if program.changes_directory() {
                hosts::tool_error("use absolute paths in a multi-device list")
            } else {
                loop {
                    let command = match program.next_command() {
                        Ok(Some(command)) => command,
                        Ok(None) => break program.finish(),
                        Err(error) => break hosts::tool_error(error),
                    };
                    rpc["params"]["arguments"]["command"] = serde_json::json!(command);
                    let request = Request::from_parts(parts.clone(), Body::from(rpc.to_string()));
                    // The existing forward future is large in debug builds.
                    // Keep one pinned allocation while the optional deadline
                    // wrapper is polled instead of duplicating its stack state.
                    let operation = Box::pin(self.forward_locked(
                        key,
                        request,
                        billing.clone(),
                        bound_session.as_ref(),
                        root_guard.as_ref(),
                    ));
                    let response = match program.await_stage(operation).await {
                        Ok(response) => response,
                        Err(_) => {
                            let _ = program
                                .record(&command, crate::shell_program::Program::stage_timeout());
                            break program.finish();
                        }
                    };
                    if !response.status().is_success() {
                        if program.is_batch() {
                            let status = response.status().as_u16();
                            let result = serde_json::json!({"isError":true,"structuredContent":{"status":"upstream_http_error","http_status":status,"operation_outcome":"unknown_inspect_before_retry"}});
                            let _ = program.record(&command, result);
                            break program.finish();
                        }
                        return response;
                    }
                    let read = hosts::stage_result(response, &rpc["id"]);
                    let response_result = match program.await_stage(read).await {
                        Ok(result) => result,
                        Err(_) => {
                            let _ = program
                                .record(&command, crate::shell_program::Program::stage_timeout());
                            break program.finish();
                        }
                    };
                    let result = match response_result {
                        Ok(result) => result,
                        Err(_) if program.is_batch() => {
                            let result = serde_json::json!({"isError":true,"structuredContent":{"status":"invalid_upstream_receipt","operation_outcome":"unknown_inspect_before_retry"}});
                            let _ = program.record(&command, result);
                            break program.finish();
                        }
                        Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
                    };
                    if let Err(error) = program.record(&command, result) {
                        break hosts::tool_error(error);
                    }
                }
            };
            let mut result = result;
            if let Some(format) = terminal {
                format.apply(&mut result);
            }
            if let Some(batch) = pending {
                batch.deliver(&self.mailboxes, key, &mut result);
            }
            let response = mcp::success(&rpc, result);
            return public_response(response, None).await;
        }
        let response = self
            .forward_locked(
                key,
                request,
                billing,
                bound_session.as_ref(),
                root_guard.as_ref(),
            )
            .await;
        let response = match terminal {
            Some(format) => {
                hosts::Decoration::Terminal(format)
                    .apply(response, None)
                    .await
            }
            None => response,
        };
        agents::Pending::response(pending, &self.mailboxes, key, response).await
    }

    async fn forward_locked(
        self: &Arc<Self>,
        key: &str,
        mut request: Request,
        billing: Option<(&Meter, HeaderValue)>,
        bound_session: Option<&RootSession>,
        root_guard: Option<&hosts::RootRequestGuard>,
    ) -> Response {
        let root = request.uri().path() == "/";
        let session_key = request
            .headers()
            .get(MCP_SESSION_HEADER)
            .map(|id| (key.to_owned(), id.clone()));
        let restricted = bound_session.is_some_and(|session| session.scope.restricted());
        let decoration = if root && request.method() == Method::POST {
            match self
                .host_shell(
                    key,
                    &mut request,
                    bound_session.is_some(),
                    restricted,
                    &billing,
                )
                .await
            {
                hosts::ShellDispatch::Forward(decoration) => decoration,
                hosts::ShellDispatch::Respond(response) => return response,
            }
        } else {
            None
        };
        let (publisher, catalog) = if let Some(session) = &bound_session {
            (self.wait_for_publisher(key, &session.publisher).await, None)
        } else {
            let path = request.uri().path();
            let accounts = self.accounts.lock_unpoisoned();
            let peers = accounts.get(key);
            let get = |name| {
                peers
                    .and_then(|peers| peers.get(name))
                    .and_then(Weak::upgrade)
                    .filter(|peer| peer.connected())
            };
            let primary =
                get(DEFAULT_PUBLISHER).or_else(|| peers?.keys().find_map(|name| get(name)));
            let is_catalog_session = self.empty_meta.has_meta_session(key, request.headers());
            if let Some(named) = path
                .strip_prefix(PUBLISHERS_DIR)
                .and_then(|tail| tail.strip_prefix('/'))
            {
                let (name, tail) = named.split_once('/').unwrap_or((named, ""));
                let local = format!("/{tail}");
                let local = request
                    .uri()
                    .query()
                    .map_or(local.clone(), |query| format!("{local}?{query}"));
                let Ok(uri) = local.parse::<Uri>() else {
                    return StatusCode::BAD_REQUEST.into_response();
                };
                let publisher = get(name);
                *request.uri_mut() = uri;
                (publisher, None)
            } else if path == USERS_DIR
                || path == PUBLISHERS_DIR
                || (path == "/" && (primary.is_none() || is_catalog_session))
            {
                let mut mounts = Mounts::from([("/".to_owned(), Mount::Directory)]);
                if path == USERS_DIR {
                    mounts.insert(USERS_DIR.to_owned(), Mount::Directory);
                    mounts.insert(PUBLISHERS_DIR.to_owned(), Mount::Directory);
                } else if path == PUBLISHERS_DIR {
                    mounts.insert(USERS_DIR.to_owned(), Mount::Directory);
                    mounts.insert(PUBLISHERS_DIR.to_owned(), Mount::Directory);
                    mounts.extend(
                        peers
                            .into_iter()
                            .flat_map(BTreeMap::keys)
                            .filter(|name| get(name).is_some())
                            .map(|name| (format!("{PUBLISHERS_DIR}/{name}"), Mount::Directory)),
                    );
                }
                (None, Some(Arc::new(mounts)))
            } else {
                (primary, None)
            }
        };
        if bound_session.is_some()
            && let Some(key) = &session_key
        {
            let mut sessions = self.root_sessions.lock_unpoisoned();
            if let Some(session) = sessions.get_mut(key) {
                if publisher.is_some() {
                    session.disconnected_since = None;
                } else if session
                    .disconnected_since
                    .get_or_insert_with(Instant::now)
                    .elapsed()
                    >= PUBLISHER_RECONNECT_GRACE
                {
                    sessions.remove(key);
                    return StatusCode::NOT_FOUND.into_response();
                }
            }
        }
        if publisher.is_none() && catalog.is_none() {
            if bound_session.is_some() {
                eprintln!("MCP session publisher unavailable after reconnect wait");
            }
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        if let Some((meter, bearer)) = &billing {
            let (parts, body) = request.into_parts();
            let body = match meter.body(body, bearer.clone(), true).await {
                Ok(body) => body,
                Err(status) => return status.into_response(),
            };
            request = Request::from_parts(parts, body);
        }
        if let Some(catalog) = catalog {
            let response = self.empty_meta.serve_catalog(key, request, catalog).await;
            let response = if let Some(tools @ hosts::Decoration::Tools { .. }) = decoration {
                tools.apply(response, None).await
            } else {
                response
            };
            return public_response(response, billing).await;
        }
        let publisher = publisher.expect("checked for a publisher or the catalog");
        if request.method() == Method::POST
            && request
                .headers()
                .get(crate::proxy::mcp::PROTOCOL_HEADER)
                .is_some_and(|v| v == crate::proxy::mcp::MODERN)
        {
            let response = hosts::stateless_root(&publisher, request).await;
            let response = if let Some(decoration) = decoration {
                decoration.apply(response, None).await
            } else {
                response
            };
            return public_response(response, billing).await;
        }
        let method = request.method().clone();
        if let Some(session) = &bound_session {
            request
                .headers_mut()
                .insert(MCP_SESSION_HEADER, session.upstream_id.clone());
        }
        match send_to_publisher(&publisher, request).await {
            Ok(response) => {
                let response = if matches!(decoration, Some(hosts::Decoration::Context))
                    && let (Some(session), Some(guard)) = (&bound_session, &root_guard)
                {
                    self.record_root_context(key, session, &guard.active, response)
                        .await
                } else if let Some(decoration) = decoration {
                    decoration.apply(response, None).await
                } else {
                    response
                };
                let mut response = public_response(response, billing).await;
                if root && response.status().is_success() {
                    let mut sessions = self.root_sessions.lock_unpoisoned();
                    if method == Method::DELETE {
                        if let Some(key) = &session_key {
                            sessions.remove(key);
                        }
                    } else if let Some((_, id)) = &session_key {
                        if id.as_bytes().starts_with(ROOT_SESSION_PREFIX.as_bytes())
                            && response.headers().contains_key(MCP_SESSION_HEADER)
                        {
                            response
                                .headers_mut()
                                .insert(MCP_SESSION_HEADER, id.clone());
                        }
                    } else if method == Method::POST
                        && let Some(upstream_id) =
                            response.headers().get(MCP_SESSION_HEADER).cloned()
                        && let Some(publisher) = publisher.tunnel()
                    {
                        if sessions.len() >= MAX_ROOT_SESSIONS {
                            sessions.retain(|_, entry| {
                                entry.last_request.elapsed() < ROOT_SESSION_IDLE
                            });
                        }
                        if sessions.len() >= MAX_ROOT_SESSIONS {
                            return StatusCode::SERVICE_UNAVAILABLE.into_response();
                        }
                        let mut nonce = [0; 16];
                        if ring::rand::SecureRandom::fill(
                            &ring::rand::SystemRandom::new(),
                            &mut nonce,
                        )
                        .is_err()
                        {
                            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                        }
                        let id = HeaderValue::from_str(&format!(
                            "{ROOT_SESSION_PREFIX}{}",
                            data_encoding::HEXLOWER.encode(&nonce)
                        ))
                        .expect("relay session ID is ASCII");
                        response
                            .headers_mut()
                            .insert(MCP_SESSION_HEADER, id.clone());
                        sessions.insert(
                            (key.to_owned(), id),
                            RootSession {
                                publisher,
                                upstream_id,
                                last_request: Instant::now(),
                                keepalive: Arc::new(tokio::sync::Mutex::new(())),
                                scope: Arc::new(hosts::RootScope::default()),
                                disconnected_since: None,
                            },
                        );
                    }
                }
                response
            }
            Err(status) => status.into_response(),
        }
    }
}

async fn send_to_publisher(
    publisher: &Publisher,
    mut request: Request,
) -> std::result::Result<Response, StatusCode> {
    let is_file = transfer::is_file_body(&request);
    let pool = if is_file {
        &publisher.transfers
    } else {
        &publisher.http
    };
    let codec = Codec::Lz4;
    let mut connection = match pool.take().await {
        Some(connection) => connection,
        None => {
            // A legacy publisher may fall back to raw when it does not offer LZ4.
            let wire = is_file.then(WireTap::default);
            let Some(local) = publisher.give(codec, wire.clone()).await else {
                eprintln!("MCP request timed out waiting for a publisher channel");
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            };
            keepalive::Connection::connect(local, wire)
                .await
                .map_err(|_| StatusCode::BAD_GATEWAY)?
        }
    };
    if let Some(wire) = &connection.wire {
        let stats = request.extensions_mut().remove::<WireStats>();
        wire.bind(stats, request.method() == Method::PUT);
    }
    *request.version_mut() = Version::HTTP_11;
    let request_is_ordinary = request
        .extensions()
        .get::<owner_terminal::Authorized>()
        .is_none();
    let headers = request.headers_mut();
    strip_hop_headers(headers);
    if request_is_ordinary {
        headers.remove(super::owner_terminal::OFFER);
        headers.remove(super::owner_terminal::SESSION);
    }
    headers.remove(header::AUTHORIZATION);
    headers.remove(header::COOKIE);
    if let Some(origin) = headers.get_mut(header::ORIGIN) {
        *origin = HeaderValue::from_static(RELAY_ORIGIN);
    }
    headers.insert(header::HOST, HeaderValue::from_static(RELAY_HOST));
    let response = connection
        .sender
        .send_request(request)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    Ok(pool.response(response, connection))
}

async fn public_response(response: Response, billing: Option<(&Meter, HeaderValue)>) -> Response {
    let (mut parts, body) = response.into_parts();
    strip_hop_headers(&mut parts.headers);
    parts.headers.remove(header::SET_COOKIE);
    parts.headers.remove("clear-site-data");
    parts
        .headers
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    parts.headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    parts.headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    let body = if let Some((meter, bearer)) = billing {
        match meter.body(body, bearer, false).await {
            Ok(body) => body,
            Err(status) => return status.into_response(),
        }
    } else {
        body
    };
    Response::from_parts(parts, body)
}

pub(super) fn same_origin(headers: &HeaderMap) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(origin) = origins.next() else {
        return true;
    };
    origins.next().is_none()
        && headers
            .get(header::HOST)
            .and_then(|host| host.to_str().ok())
            .is_some_and(|host| origin == format!("https://{host}").as_str())
}

async fn serve_channel(
    upgraded: upgrade::OnUpgrade,
    lease: Lease,
    lz4: bool,
    allow_64k: bool,
) -> Result<()> {
    let socket = timeout(IO_TIMEOUT, upgraded).await??;
    let ws_chunk = if allow_64k {
        super::LARGE_CHUNK_SIZE
    } else {
        super::CHUNK_SIZE
    };
    let mut channel = WebSocketStream::from_raw_socket(
        TokioIo::new(socket),
        Role::Server,
        Some(super::websocket_config_for_chunk(ws_chunk)),
    )
    .await;
    let mut assignment = lease.0.park_channel()?;
    let Assignment {
        stream,
        codec,
        wire,
        started,
    } = loop {
        tokio::select! {
            assigned = &mut assignment => break assigned?,
            frame = timeout(PEER_TIMEOUT, channel.next()) => {
                let frame = frame?;
                    match frame.transpose()? {
                        Some(Message::Ping(_)) => timeout(IO_TIMEOUT, channel.flush()).await??,
                        Some(Message::Pong(_)) => {},
                        Some(Message::Close(_)) | None => return Ok(()),
                        _ => return Err("unexpected idle tunnel frame".into()),
                    }
            }
        }
    };
    let codec = if lz4 { codec } else { Codec::Raw }.with_64k(allow_64k);
    timeout(IO_TIMEOUT, channel.send(Message::text(codec.start()))).await??;
    if let Some(started) = started {
        let _ = started.send(true);
    }
    bridge_with_stats(channel, stream, codec, wire).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn public_routes_hide_internal_mounts_without_meter() {
        let relay = Arc::new(Relay {
            credentials: Credentials::OAuth(ring::hmac::Key::new(
                ring::hmac::HMAC_SHA256,
                b"public-route-test-key",
            )),
            meter: None,
            native_owner_terminal: false,
            public_url: "https://receiver.example".into(),
            accounts: Mutex::new(BTreeMap::new()),
            publishers_changed: Notify::new(),
            root_sessions: Mutex::new(HashMap::new()),
            root_scopes: hosts::RootScopes::default(),
            empty_meta: Proxy::empty_meta(),
            access_sessions: access::AccessSessions::default(),
            mailboxes: Default::default(),
            transfers: crate::tunnel::server::transfer::Transfers::default(),
            networks: crate::tunnel::server::network::Networks::default(),
            tools: Arc::new(tools::ToolRegistry::default()),
            draining: AtomicBool::new(false),
        });
        let permit = Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap();
        let permit = Arc::new(permit);
        for path in [
            "/mcp/_",
            "/mcp/_/",
            "/mcp/_/meta",
            "/mcp/_/meta?view=1",
            "/mcp/_users/me/laptop/_",
            "/mcp/_users/me/laptop/_/meta/",
            "/mcp/_users/alice/_/meta",
            "/mcp/_users/alice/~laptop/_/meta",
            "/mcp/%5f/meta",
            "/mcp/_users/me/laptop/%5f/meta",
            "/mcp/_users/me/laptop/./_/meta",
            "/mcp/_users/alice//_/meta",
        ] {
            for method in [Method::GET, Method::POST, Method::DELETE, Method::OPTIONS] {
                let request = Request::builder()
                    .method(method.clone())
                    .uri(path)
                    .body(Body::empty())
                    .unwrap();
                let response = relay.route(request, permit.clone()).await;
                assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method} {path}");
                assert!(!response.headers().contains_key(header::WWW_AUTHENTICATE));
            }
        }
        for path in [
            "/mcp",
            "/mcp/",
            "/mcp/docs/_/meta",
            "/mcp/_notes",
            "/mcp/_users/me",
            "/mcp/_users/me/laptop/docs",
            "/mcp/_users/me/laptop/_notes",
            "/mcp/_users/alice",
            "/mcp/_users/alice/laptop/docs/_/meta",
            "/mcp/_users/alice/~laptop/docs",
            "/mcp/_users/alice/~laptop/_notes",
        ] {
            let request = Request::post(path).body(Body::empty()).unwrap();
            let response = relay.route(request, permit.clone()).await;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
            assert!(response.headers().contains_key(header::WWW_AUTHENTICATE));
        }

        let audience = data_encoding::BASE64URL_NOPAD.encode(
            ring::digest::digest(&ring::digest::SHA256, b"https://receiver.example/mcp").as_ref(),
        );
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 300;
        let payload =
            format!("wag-oauth1.42~mcp~{audience}~0123456789abcdef0123456789abcdef.{expires}");
        let tag = ring::hmac::sign(
            &ring::hmac::Key::new(ring::hmac::HMAC_SHA256, b"public-route-test-key"),
            payload.as_bytes(),
        );
        let token = format!(
            "{payload}.{}",
            data_encoding::BASE64URL_NOPAD.encode(tag.as_ref())
        );
        let request = Request::post("/mcp")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            relay.route(request, permit.clone()).await.status(),
            StatusCode::UNAUTHORIZED,
            "workload credentials must never bypass the live Meter policy"
        );

        let health = Request::get("/healthz").body(Body::empty()).unwrap();
        assert_eq!(
            relay.route(health, permit.clone()).await.status(),
            StatusCode::OK
        );
        let ready = Request::get("/readyz").body(Body::empty()).unwrap();
        assert_eq!(
            relay.route(ready, permit.clone()).await.status(),
            StatusCode::OK
        );

        relay.draining.store(true, Ordering::Release);
        let health_draining = Request::get("/healthz").body(Body::empty()).unwrap();
        assert_eq!(
            relay.route(health_draining, permit.clone()).await.status(),
            StatusCode::OK,
            "liveness probe stays 200 while draining"
        );
        let ready_draining = Request::get("/readyz").body(Body::empty()).unwrap();
        assert_eq!(
            relay.route(ready_draining, permit.clone()).await.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "readiness probe flips to 503 while draining"
        );
        let tunnel_draining = Request::get("/tunnel").body(Body::empty()).unwrap();
        assert_eq!(
            relay.route(tunnel_draining, permit).await.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "new tunnel upgrades are rejected while draining"
        );
    }

    #[tokio::test]
    async fn server_run_until_shutdown_drains_cleanly() {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        let tls = ServerConfig::builder_with_provider(Arc::new(crate::tls_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.cert.der().clone()],
                PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into()),
            )
            .unwrap();
        let relay = Relay::test_relay("https://localhost", b"shutdown-test-key");
        let server = Server {
            address: "127.0.0.1:0".parse().unwrap(),
            tls: Arc::new(RwLock::new(TlsAcceptor::from(Arc::new(tls)))),
            tls_paths: None,
            relay: relay.clone(),
            metrics: Arc::new(ServerMetrics::new()),
        };
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            server
                .run_until_shutdown(
                    async move {
                        let _ = stop_rx.await;
                        Ok(())
                    },
                    Duration::from_secs(2),
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!relay.draining.load(Ordering::Acquire));
        stop_tx.send(()).unwrap();
        let outcome = timeout(Duration::from_secs(2), handle)
            .await
            .expect("server shutdown timed out")
            .expect("server task panicked");
        assert!(outcome.is_ok(), "expected clean shutdown, got: {outcome:?}");
        assert!(relay.draining.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn server_reload_tls_swaps_valid_cert_and_fails_closed_on_invalid() {
        let dir =
            std::env::temp_dir().join(format!("ssmcp-tls-reload-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cert_path = dir.join("cert.pem");
        let key_path = dir.join("key.pem");

        let encode_pem = |label: &str, der: &[u8]| {
            let b64 = data_encoding::BASE64.encode(der);
            format!("-----BEGIN {label}-----\n{b64}\n-----END {label}-----\n")
        };
        let write_cert = |cn: &str| {
            let cert = rcgen::generate_simple_self_signed(vec![cn.to_owned()]).unwrap();
            std::fs::write(
                &cert_path,
                encode_pem("CERTIFICATE", cert.cert.der().as_ref()),
            )
            .unwrap();
            std::fs::write(
                &key_path,
                encode_pem("PRIVATE KEY", &cert.signing_key.serialize_der()),
            )
            .unwrap();
        };

        write_cert("first.localhost");
        let acceptor = load_tls_acceptor(&cert_path, &key_path).unwrap();
        let server = Server {
            address: "127.0.0.1:0".parse().unwrap(),
            tls: Arc::new(RwLock::new(acceptor)),
            tls_paths: Some((cert_path.clone(), key_path.clone())),
            relay: Relay::test_relay("https://localhost", b"reload-test-key"),
            metrics: Arc::new(ServerMetrics::new()),
        };

        write_cert("second.localhost");
        assert!(server.reload_tls().is_ok());
        assert_eq!(server.metrics.tls_reloads.load(Ordering::Relaxed), 1);

        std::fs::write(&cert_path, "not a valid pem").unwrap();
        assert!(server.reload_tls().is_err());
        assert_eq!(
            server.metrics.tls_reloads.load(Ordering::Relaxed),
            1,
            "failed reload must not increment reload counter or poison acceptor"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
