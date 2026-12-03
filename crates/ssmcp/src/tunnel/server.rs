use axum::http::{HeaderValue, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use ring::digest::{self, Digest, SHA256};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    sync::{Notify, Semaphore, oneshot},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::{
    accept_hdr_async_with_config,
    tungstenite::{
        Message,
        handshake::server::{ErrorResponse, Request, Response},
    },
};

use super::{
    IO_TIMEOUT, MAX_CONNECTIONS, PEER_TIMEOUT, PORT_HEADER, SESSION_HEADER, START, bridge, token,
    websocket_config,
};
use crate::{Result, config::valid_name};

const MAX_IDLE_PER_USER: usize = 8;
const ASSIGN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AccountConfig {
    pub(crate) port: u16,
    pub(crate) token_env: String,
}

struct Account {
    port: u16,
    digest: Digest,
    idle: Mutex<Vec<oneshot::Sender<TcpStream>>>,
    available: Notify,
    owner: Mutex<Option<(HeaderValue, usize)>>,
}

struct Lease(Arc<Account>);

impl Drop for Lease {
    fn drop(&mut self) {
        let mut owner = self.0.owner.lock().expect("tunnel owner poisoned");
        if let Some((_, channels)) = owner.as_mut() {
            *channels -= 1;
            if *channels == 0 {
                *owner = None;
            }
        }
    }
}

impl Account {
    fn claim(self: &Arc<Self>, session: HeaderValue) -> Option<Lease> {
        let mut owner = self.owner.lock().expect("tunnel owner poisoned");
        match owner.as_mut() {
            None => *owner = Some((session, 1)),
            Some((current, channels)) if *current == session => *channels += 1,
            Some(_) => return None,
        }
        Some(Lease(self.clone()))
    }

    fn park(&self) -> Result<oneshot::Receiver<TcpStream>> {
        let (send, receive) = oneshot::channel();
        let mut idle = self.idle.lock().expect("idle tunnel pool poisoned");
        idle.retain(|sender| !sender.is_closed());
        if idle.len() >= MAX_IDLE_PER_USER {
            return Err("idle tunnel pool full".into());
        }
        idle.push(send);
        self.available.notify_one();
        Ok(receive)
    }

    async fn give(&self, mut stream: TcpStream) {
        let deadline = tokio::time::Instant::now() + ASSIGN_TIMEOUT;
        loop {
            let next = self.idle.lock().expect("idle tunnel pool poisoned").pop();
            if let Some(next) = next {
                match next.send(stream) {
                    Ok(()) => return,
                    Err(returned) => stream = returned,
                }
            } else if tokio::time::timeout_at(deadline, self.available.notified())
                .await
                .is_err()
            {
                let unavailable = b"HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
                let _ = timeout(IO_TIMEOUT, stream.write_all(unavailable)).await;
                return;
            }
        }
    }
}

pub(crate) struct Server {
    address: SocketAddr,
    tls: TlsAcceptor,
    accounts: Arc<BTreeMap<String, Arc<Account>>>,
}

impl Server {
    pub(crate) fn new(
        address: SocketAddr,
        cert: &Path,
        key: &Path,
        users: BTreeMap<String, AccountConfig>,
    ) -> Result<Self> {
        if users.is_empty() {
            return Err("configure at least one tunnel user".into());
        }

        let mut accounts = BTreeMap::new();
        let mut ports = std::collections::BTreeSet::new();
        let mut tokens = Vec::<Digest>::new();
        for (name, user) in users {
            if !valid_name(&name) || user.port == 0 || !ports.insert(user.port) {
                return Err(
                    format!("invalid tunnel user or duplicate/invalid port for {name:?}").into(),
                );
            }
            let digest = digest::digest(&SHA256, token(&user.token_env)?.as_bytes());
            if tokens.iter().any(|old| old.as_ref() == digest.as_ref()) {
                return Err("each tunnel user must have a separate token".into());
            }
            tokens.push(digest);
            accounts.insert(
                name,
                Arc::new(Account {
                    port: user.port,
                    digest,
                    idle: Mutex::new(Vec::new()),
                    available: Notify::new(),
                    owner: Mutex::new(None),
                }),
            );
        }

        let certs =
            CertificateDer::pem_file_iter(cert)?.collect::<std::result::Result<Vec<_>, _>>()?;
        let key = PrivateKeyDer::from_pem_file(key)?;
        let tls =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()?
                .with_no_client_auth()
                .with_single_cert(certs, key)?;
        Ok(Self {
            address,
            tls: TlsAcceptor::from(Arc::new(tls)),
            accounts: Arc::new(accounts),
        })
    }

    pub(crate) async fn run(self) -> Result<()> {
        // Bind every socket before accepting traffic, so partial configuration never goes live.
        let tunnel = TcpListener::bind(self.address).await?;
        let mut mounts = Vec::new();
        for (name, account) in self.accounts.iter() {
            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, account.port));
            let listener = TcpListener::bind(addr)
                .await
                .map_err(|error| format!("{name} mount {addr}: {error}"))?;
            mounts.push((name, account, listener));
        }
        eprintln!("ssmcpd HTTPS tunnel on {}", tunnel.local_addr()?);
        let mut listeners = JoinSet::new();
        for (name, account, listener) in mounts {
            eprintln!("ssmcpd {name} mounts on http://{}", listener.local_addr()?);
            listeners.spawn(serve_mount(listener, account.clone()));
        }

        let limit = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let mut channels = JoinSet::new();
        loop {
            tokio::select! {
                accepted = tunnel.accept() => {
                    let (stream, _) = accepted?;
                    if let Ok(permit) = limit.clone().try_acquire_owned() {
                        let (tls, accounts) = (self.tls.clone(), self.accounts.clone());
                        channels.spawn(async move {
                            let _permit = permit;
                            serve_channel(stream, tls, accounts).await
                        });
                    }
                }
                Some(result) = channels.join_next() => {
                    // TLS failures and unauthorized upgrades are ordinary network events.
                    let _ = result?;
                }
                Some(result) = listeners.join_next() => return result?,
            }
        }
    }
}

async fn serve_mount(listener: TcpListener, account: Arc<Account>) -> Result<()> {
    loop {
        let (stream, _) = listener.accept().await?;
        account.give(stream).await;
    }
}

async fn serve_channel(
    stream: TcpStream,
    tls: TlsAcceptor,
    accounts: Arc<BTreeMap<String, Arc<Account>>>,
) -> Result<()> {
    let mut authenticated = None;
    let mut channel = timeout(IO_TIMEOUT, async {
        let stream = tls.accept(stream).await?;
        #[expect(
            clippy::result_large_err,
            reason = "tungstenite requires this HTTP response type"
        )]
        let authorize = |request: &Request, mut reply: Response| {
            let Some(account) = authenticate(request, &accounts) else {
                let mut denied = ErrorResponse::new(None);
                *denied.status_mut() = StatusCode::UNAUTHORIZED;
                return Err(denied);
            };
            reply
                .headers_mut()
                .insert(PORT_HEADER, HeaderValue::from(account.port));
            let mut sessions = request.headers().get_all(SESSION_HEADER).iter();
            let session = sessions.next().filter(|session| {
                session.len() == 32 && session.as_bytes().iter().all(u8::is_ascii_hexdigit)
            });
            let Some(lease) = session
                .filter(|_| sessions.next().is_none())
                .and_then(|session| account.claim(session.clone()))
            else {
                let mut denied = ErrorResponse::new(None);
                *denied.status_mut() = StatusCode::CONFLICT;
                return Err(denied);
            };
            authenticated = Some(lease);
            Ok(reply)
        };
        accept_hdr_async_with_config(stream, authorize, Some(websocket_config())).await
    })
    .await??;
    let lease = authenticated.ok_or("missing authenticated tunnel user")?;
    let mut assignment = lease.0.park()?;
    let stream = loop {
        tokio::select! {
            assigned = &mut assignment => break assigned?,
            frame = timeout(PEER_TIMEOUT, channel.next()) => {
                let frame = frame?;
                    match frame.transpose()? {
                        Some(Message::Ping(_)) => timeout(IO_TIMEOUT, channel.flush()).await??,
                        Some(Message::Pong(_)) => {},
                        _ => return Err("idle client closed".into()),
                    }
            }
        }
    };
    timeout(IO_TIMEOUT, channel.send(Message::text(START))).await??;
    bridge(channel, stream).await
}

fn authenticate<'a>(
    request: &Request,
    accounts: &'a BTreeMap<String, Arc<Account>>,
) -> Option<&'a Arc<Account>> {
    if request.headers().contains_key(header::ORIGIN) || request.uri().query().is_some() {
        return None;
    }
    let account = accounts.get(request.uri().path().strip_prefix("/tunnel/")?)?;
    let mut headers = request.headers().get_all(header::AUTHORIZATION).iter();
    let supplied = headers.next()?.to_str().ok()?.strip_prefix("Bearer ")?;
    if headers.next().is_some() || supplied.len() > 256 {
        return None;
    }
    let supplied = digest::digest(&SHA256, supplied.as_bytes());
    bool::from(supplied.as_ref().ct_eq(account.digest.as_ref())).then_some(account)
}
