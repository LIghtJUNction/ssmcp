use crate::{Result, config::Host, proxy::Proxy, publisher_oauth::Session};
use axum::http::{HeaderValue, Request, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, pem::PemObject},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::duplex,
    net::TcpStream,
    task::JoinSet,
    time::{Instant, interval_at, sleep, timeout},
};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{Message, client::IntoClientRequest},
};

use super::{
    CHUNK_SIZE, IO_TIMEOUT, MAX_CONNECTIONS, PEER_TIMEOUT, PING_INTERVAL, PUBLISHER_ERROR,
    PUBLISHER_HEADER, SESSION_HEADER, START, bridge, websocket_config,
};

struct Channel {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    #[cfg(target_os = "android")]
    _status: Option<crate::client::android::Connection>,
}
const IDLE_CONNECTIONS: usize = 2;
const RETRY_DELAY: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub(crate) enum PublisherConflict {
    AccountLimit,
    NameTaken(Option<HeaderValue>),
    Legacy,
}

impl std::fmt::Display for PublisherConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AccountLimit => f.write_str("this account already has a connected publisher (HTTP 409). Administrators and accounts with paid traffic can connect multiple named publishers"),
            Self::NameTaken(name) => write!(f, "publisher name {} already has a live connection (HTTP 409). Choose a different publisher name or stop the existing service", name.as_ref().and_then(|v| v.to_str().ok()).unwrap_or("default")),
            Self::Legacy => f.write_str("another publisher is already connected (HTTP 409 Conflict)"),
        }
    }
}

impl std::error::Error for PublisherConflict {}

pub(crate) fn client_tls(config: &Host) -> Result<ClientConfig> {
    let mut roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(file) = &config.ca_file {
        for cert in CertificateDer::pem_file_iter(file)? {
            roots.add(cert?)?;
        }
    }
    Ok(
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

#[derive(Clone)]
pub(crate) struct Client {
    url: Arc<str>,
    authorization: Arc<Session>,
    tls: Arc<ClientConfig>,
    proxy: Arc<Proxy>,
    session: HeaderValue,
    publisher: Option<HeaderValue>,
    #[cfg(target_os = "android")]
    status: Option<crate::client::android::PublisherStatus>,
}

impl Client {
    pub(crate) fn new(destination: &str, config: &Host, proxy: Arc<Proxy>) -> Result<Self> {
        let (username, hostname) = destination.split_once('@').ok_or("expected user@server")?;
        let authorization = Arc::new(Session::new(destination, config)?);
        let tls = client_tls(config)?;
        let mut nonce = [0; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
            .map_err(|_| "cannot generate tunnel session identity")?;
        let session = nonce
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let mut url = url::Url::parse(&format!("wss://{hostname}:{}", config.server_port))?;
        url.set_path(&format!("/tunnel/{username}"));
        Ok(Self {
            url: url.as_str().into(),
            authorization,
            tls: Arc::new(tls),
            proxy,
            session: HeaderValue::from_str(&session)?,
            publisher: config
                .publisher
                .as_deref()
                .map(HeaderValue::from_str)
                .transpose()?,
            #[cfg(target_os = "android")]
            status: None,
        })
    }

    #[cfg(target_os = "android")]
    pub(crate) fn with_android_status(
        mut self,
        status: Option<crate::client::android::PublisherStatus>,
    ) -> Self {
        self.status = status;
        self
    }

    async fn dial(&self) -> Result<Channel> {
        let mut request: Request<()> = self.url.as_ref().into_client_request()?;
        let authorization = self.authorization.header().await?;
        request
            .headers_mut()
            .insert(header::AUTHORIZATION, authorization);
        request
            .headers_mut()
            .insert(SESSION_HEADER, self.session.clone());
        if let Some(publisher) = &self.publisher {
            request
                .headers_mut()
                .insert(PUBLISHER_HEADER, publisher.clone());
        }
        // Avoid reporting peer-provided response bodies or headers in diagnostics.
        let (channel, response) = timeout(
            IO_TIMEOUT,
            connect_async_tls_with_config(
                request,
                Some(websocket_config()),
                true,
                Some(Connector::Rustls(self.tls.clone())),
            ),
        )
        .await?
        .map_err(|error| -> crate::Error {
            match error {
                tokio_tungstenite::tungstenite::Error::Http(response)
                    if response.status() == StatusCode::CONFLICT =>
                {
                    match response
                        .headers()
                        .get(PUBLISHER_ERROR)
                        .and_then(|value| value.to_str().ok())
                    {
                        Some("account-limit") => PublisherConflict::AccountLimit,
                        Some("name-in-use") => PublisherConflict::NameTaken(self.publisher.clone()),
                        _ => PublisherConflict::Legacy,
                    }
                    .into()
                }
                tokio_tungstenite::tungstenite::Error::Http(response) => {
                    let status = response.status();
                    let detail = match status {
                        StatusCode::UNAUTHORIZED => ". Check that the credential is current and belongs to this connection and publisher name",
                        StatusCode::FORBIDDEN => ". This account is not authorized to publish under the configured connection name",
                        _ => "",
                    };
                    format!("ssmcpd refused the tunnel with HTTP {status}{detail}").into()
                }
                other => other.to_string().into(),
            }
        })?;
        if self
            .publisher
            .as_ref()
            .is_some_and(|expected| response.headers().get(PUBLISHER_HEADER) != Some(expected))
        {
            return Err("receiver does not support named publishers; update ssmcpd".into());
        }
        Ok(Channel {
            socket: channel,
            #[cfg(target_os = "android")]
            _status: self.status.as_ref().map(|status| status.connected()),
        })
    }

    pub(crate) async fn run(self, ready: impl FnOnce()) -> Result<()> {
        let first = self.dial().await?;
        ready();

        let mut waiting = JoinSet::new();
        let mut active = JoinSet::new();
        waiting.spawn(wait_for_start(first));
        for _ in 1..IDLE_CONNECTIONS {
            waiting.spawn(self.clone().connect_and_wait(false));
        }
        loop {
            tokio::select! {
                Some(result) = waiting.join_next() => {
                    match result? {
                        Ok(channel) => {
                            if active.len() < MAX_CONNECTIONS {
                                let proxy = self.proxy.clone();
                                active.spawn(async move {
                                    let Channel { socket, .. } = channel;
                                    #[cfg(target_os = "android")]
                                    let _status = channel._status;
                                    let (local, tunnel) = duplex(CHUNK_SIZE);
                                    tokio::select! {
                                        result = bridge(socket, tunnel) => result,
                                        result = async {
                                            proxy.serve(local).await?;
                                            // Let the bridge drain the HTTP response after the connection closes.
                                            std::future::pending().await
                                        } => result,
                                    }
                                });
                            }
                            waiting.spawn(self.clone().connect_and_wait(false));
                        }
                        Err(error) => {
                            eprintln!("ssmcp tunnel: {error}");
                            waiting.spawn(self.clone().connect_and_wait(true));
                        }
                    }
                }
                Some(result) = active.join_next() => {
                    if let Err(error) = result? {
                        eprintln!("ssmcp stream: {error}");
                    }
                }
            }
        }
    }

    async fn connect_and_wait(self, retry: bool) -> Result<Channel> {
        if retry {
            sleep(RETRY_DELAY).await;
        }
        wait_for_start(self.dial().await?).await
    }
}

async fn wait_for_start(mut channel: Channel) -> Result<Channel> {
    let mut ping = interval_at(Instant::now() + PING_INTERVAL, PING_INTERVAL);
    let peer_deadline = sleep(PEER_TIMEOUT);
    tokio::pin!(peer_deadline);
    loop {
        tokio::select! {
            frame = channel.socket.next() => {
                peer_deadline.as_mut().reset(Instant::now() + PEER_TIMEOUT);
                match frame.transpose()? {
                    Some(Message::Text(message)) if message == START => return Ok(channel),
                    Some(Message::Ping(_)) => timeout(IO_TIMEOUT, channel.socket.flush()).await??,
                    Some(Message::Pong(_)) => {},
                    _ => return Err("idle tunnel closed before assignment".into()),
                }
            }
            _ = ping.tick() => {
                timeout(IO_TIMEOUT, channel.socket.send(Message::Ping(Default::default()))).await??;
            }
            _ = &mut peer_deadline => return Err("tunnel peer timed out".into()),
        }
    }
}
