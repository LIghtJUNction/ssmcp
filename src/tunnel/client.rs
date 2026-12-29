use crate::{
    Result,
    config::{Compression, Host, Transfer, TunnelConnect},
    proxy::PublisherProxy,
    publisher_oauth::{Browser, Session},
};
use axum::http::{HeaderValue, Request, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::duplex,
    net::{TcpSocket, TcpStream},
    task::{AbortHandle, JoinSet},
    time::{Instant, MissedTickBehavior, interval_at, sleep, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, client_async_with_config,
    tungstenite::{Message, client::IntoClientRequest},
};

use tokio_rustls::TlsConnector;
use url::Url;

use super::owner_terminal;
use super::{
    Codec, IO_TIMEOUT, MAX_CONNECTIONS, PEER_TIMEOUT, PING_INTERVAL, PUBLISHER_ERROR,
    PUBLISHER_HEADER, SESSION_HEADER, WRITE_TIMEOUT, compression, configure_tcp_stream,
};

struct Channel {
    codec: Codec,
    desktop: Option<crate::client::desktop::Connection>,
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    publisher_name: Option<String>,
    #[cfg(target_os = "android")]
    _status: Option<crate::client::android::Connection>,
}
const MIN_IDLE_CONNECTIONS: usize = 2;
const MAX_IDLE_CONNECTIONS: usize = 8;
const IDLE_SCALE_DOWN_AFTER: Duration = Duration::from_secs(60);
const HEALTHY_CONNECTION_MIN_AGE: Duration = Duration::from_secs(15);
const HEALTHY_RECONNECT_DELAY: Duration = Duration::from_millis(100);
const RETRY_DELAY: Duration = Duration::from_secs(2);
const CONFLICT_RETRY_DELAY: Duration = Duration::from_secs(120);

fn desired_idle_connections(active: usize) -> usize {
    active
        .saturating_add(MIN_IDLE_CONNECTIONS)
        .min(MAX_IDLE_CONNECTIONS)
}

fn retry_delay(failures: u32) -> Duration {
    (RETRY_DELAY * (1 << failures.min(3))).min(Duration::from_secs(15))
}

fn reconnect_base_delay(was_healthy: bool, is_conflict: bool, failures: u32) -> Duration {
    if is_conflict {
        CONFLICT_RETRY_DELAY
    } else if was_healthy {
        HEALTHY_RECONNECT_DELAY
    } else {
        retry_delay(failures)
    }
}

fn reconnect_delay(base: Duration, is_conflict: bool, random_u32: u32) -> Duration {
    let base_ms = base.as_millis() as u64;
    let spread_ms = if is_conflict {
        (base_ms / 4).min(30_000)
    } else {
        base_ms
    }
    .max(1);
    base + Duration::from_millis(u64::from(random_u32) % spread_ms)
}

fn error_is_publisher_conflict(error: &(dyn std::error::Error + 'static)) -> bool {
    if error.is::<PublisherConflict>() {
        return true;
    }
    let mut source = error.source();
    while let Some(err) = source {
        if err.is::<PublisherConflict>() {
            return true;
        }
        source = err.source();
    }
    let msg = error.to_string();
    msg.contains("HTTP 409")
        || msg.contains("already uses this name")
        || msg.contains("already connected")
}

#[derive(Debug)]
pub(crate) enum PublisherConflict {
    AccountLimit,
    NameInUse,
    Legacy,
}

impl std::fmt::Display for PublisherConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AccountLimit => f.write_str("the relay is running a version that limits this account to one publisher (HTTP 409)"),
            Self::NameInUse => f.write_str("another publisher already uses this name (HTTP 409); choose a unique publisher_name or stop your own previous publisher; do not replace another device"),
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
        ClientConfig::builder_with_provider(Arc::new(crate::tls_provider()))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

#[cfg(target_os = "linux")]
fn is_virtual_interface_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(lower.as_str(), "lo" | "mihomo" | "meta")
        || lower.starts_with("tun")
        || lower.starts_with("tap")
        || lower.starts_with("utun")
        || lower.starts_with("wg")
        || lower.starts_with("tailscale")
        || lower.starts_with("zt")
        || lower.starts_with("docker")
        || lower.starts_with("br-")
        || lower.starts_with("veth")
        || lower.starts_with("virbr")
}

#[cfg(target_os = "linux")]
fn is_interface_fallback_error(err: &std::io::Error) -> bool {
    // ENODEV=19, ENETDOWN=100, ENETUNREACH=101, EHOSTUNREACH=113
    matches!(err.raw_os_error(), Some(19 | 100 | 101 | 113))
}

#[cfg(target_os = "linux")]
fn parse_default_route_uplinks(route_table: &str, skip: &str) -> Vec<(u32, String)> {
    let mut candidates = Vec::new();
    for line in route_table.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 8 {
            continue;
        }
        let iface = cols[0];
        let dest = cols[1];
        let flags = u32::from_str_radix(cols[3], 16).unwrap_or(0);
        let metric = cols[6].parse::<u32>().unwrap_or(u32::MAX);
        if dest != "00000000" || (flags & 0x1) == 0 {
            continue;
        }
        if iface == skip || is_virtual_interface_name(iface) {
            continue;
        }
        candidates.push((metric, iface.to_string()));
    }
    candidates.sort_by_key(|(metric, name)| (*metric, name.clone()));
    candidates.dedup_by(|a, b| a.1 == b.1);
    candidates
}

#[cfg(target_os = "linux")]
fn detect_physical_uplink(skip: &str) -> Option<String> {
    let route_table = std::fs::read_to_string("/proc/net/route").ok()?;
    for (_, iface) in parse_default_route_uplinks(&route_table, skip) {
        let state_path = format!("/sys/class/net/{iface}/operstate");
        if let Ok(state) = std::fs::read_to_string(state_path)
            && state.trim().eq_ignore_ascii_case("up")
        {
            return Some(iface);
        }
    }
    None
}

async fn connect_via_address(
    address: std::net::SocketAddr,
    interface: Option<&str>,
) -> std::io::Result<TcpStream> {
    let socket = if address.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    #[cfg(target_os = "linux")]
    if let Some(interface) = interface {
        socket.bind_device(Some(interface.as_bytes()))?;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = interface;
    socket.connect(address).await
}

pub(crate) async fn connect_tls(
    tls: &Arc<ClientConfig>,
    url: &Url,
    connection: Option<&TunnelConnect>,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
    #[cfg(not(target_os = "linux"))]
    if connection.is_some_and(|connection| connection.interface.is_some()) {
        return Err("tunnel_connect.interface is only supported on Linux".into());
    }
    let host = url
        .host_str()
        .ok_or("missing tunnel host")?
        .trim_matches(['[', ']']);
    let port = url.port_or_known_default().ok_or("missing tunnel port")?;
    timeout(IO_TIMEOUT, async {
        let stream = if let Some(connection) = connection {
            let iface = connection.interface.as_deref();
            match connect_via_address(connection.address, iface).await {
                Ok(stream) => stream,
                #[cfg(target_os = "linux")]
                Err(err) if iface.is_some() && is_interface_fallback_error(&err) => {
                    let configured = iface.unwrap_or_default();
                    let mut connected = None;
                    if let Some(fallback_iface) = detect_physical_uplink(configured) {
                        eprintln!(
                            "ssmcp: tunnel_connect.interface '{configured}' unavailable ({err}); trying active uplink '{fallback_iface}'"
                        );
                        if let Ok(stream) =
                            connect_via_address(connection.address, Some(&fallback_iface)).await
                        {
                            connected = Some(stream);
                        }
                    }
                    if let Some(stream) = connected {
                        stream
                    } else {
                        eprintln!(
                            "ssmcp: tunnel_connect.interface '{configured}' unavailable ({err}); falling back to default route"
                        );
                        match connect_via_address(connection.address, None).await {
                            Ok(stream) => stream,
                            Err(_) => TcpStream::connect((host, port)).await?,
                        }
                    }
                }
                #[cfg(target_os = "linux")]
                Err(err) if iface.is_none() && is_interface_fallback_error(&err) => {
                    TcpStream::connect((host, port)).await?
                }
                Err(err) => return Err(err.into()),
            }
        } else {
            TcpStream::connect((host, port)).await?
        };
        configure_tcp_stream(&stream)?;
        Ok(TlsConnector::from(tls.clone())
            .connect(ServerName::try_from(host.to_owned())?, stream)
            .await?)
    })
    .await?
}

#[derive(Clone)]
pub(crate) struct Client {
    url: Arc<str>,
    authorization: Arc<Session>,
    tls: Arc<ClientConfig>,
    proxy: Arc<PublisherProxy>,
    session: HeaderValue,
    publisher_name: Option<HeaderValue>,
    tunnel_connect: Option<TunnelConnect>,
    transfer: Transfer,
    desktop: Option<Arc<crate::client::desktop::Publisher>>,
    #[cfg(target_os = "android")]
    status: Option<crate::client::android::PublisherStatus>,
    owner_terminal: Option<Arc<owner_terminal::Binding>>,
}

struct NetworkLifetime(Arc<PublisherProxy>);
impl Drop for NetworkLifetime {
    fn drop(&mut self) {
        self.0.invalidate_network();
    }
}

fn offer_transfer(request: &mut Request<()>, transfer: Transfer) {
    if transfer.compression == Compression::Auto {
        request.headers_mut().insert(
            compression::HEADER,
            HeaderValue::from_static(compression::OFFER),
        );
    }
    request.headers_mut().insert(
        compression::FRAME_SIZE_HEADER,
        HeaderValue::from_static(compression::FRAME_SIZE_64K),
    );
    if transfer.streaming_sha256 {
        request
            .headers_mut()
            .insert("x-ssmcp-stream-sha256", HeaderValue::from_static("v1"));
    }
}

impl Client {
    pub(crate) async fn new(
        destination: &str,
        config: &Host,
        proxy: Arc<PublisherProxy>,
        browser: Option<Browser>,
        meter_owner_profile: Option<&std::path::Path>,
        authorized: Option<Session>,
    ) -> Result<Self> {
        #[cfg(not(target_os = "linux"))]
        if config
            .tunnel_connect
            .as_ref()
            .is_some_and(|connection| connection.interface.is_some())
        {
            return Err("tunnel_connect.interface is only supported on Linux".into());
        }
        // Setup has already verified the relay, which may differ from the login host.
        let authorization = match authorized {
            Some(session) => session,
            None => Session::new(destination, config, browser).await?,
        };
        // The authorization label and tunnel identity share the same resolved value.
        let publisher_name = authorization
            .publisher_name()
            .map(HeaderValue::from_str)
            .transpose()?;
        let authorization = Arc::new(match meter_owner_profile {
            Some(profile) => authorization.with_meter_owner_profile(profile, destination)?,
            None => authorization,
        });
        let tls = authorization.tls();
        let mut nonce = [0; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
            .map_err(|_| "cannot generate tunnel session identity")?;
        let session = data_encoding::HEXLOWER.encode(&nonce);
        let url = authorization.tunnel_url();
        proxy.configure_network(crate::proxy::network::RelayConnection {
            authorization: authorization.clone(),
            connection: config.tunnel_connect.clone(),
        });
        Ok(Self {
            url: url.as_str().into(),
            authorization,
            tls,
            proxy,
            session: HeaderValue::from_str(&session)?,
            publisher_name,
            tunnel_connect: config.tunnel_connect.clone(),
            transfer: config.transfer,
            desktop: crate::client::desktop::Publisher::new(destination),
            #[cfg(target_os = "android")]
            status: None,
            owner_terminal: None,
        })
    }

    pub(crate) fn relay_authority(&self) -> &str {
        self.authorization.relay_authority()
    }

    #[cfg(target_os = "android")]
    pub(crate) fn with_android_status(
        mut self,
        status: Option<crate::client::android::PublisherStatus>,
    ) -> Self {
        self.status = status;
        self
    }

    pub(crate) fn with_owner_terminal(
        mut self,
        selected: &[crate::client::windows_shells::Shell],
    ) -> Result<Self> {
        if selected.is_empty() {
            return Ok(self);
        }
        let mut nonce = [0; 32];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
            .map_err(|_| "cannot generate owner-terminal identity")?;
        let mut proof = HeaderValue::from_str(&data_encoding::HEXLOWER.encode(&nonce))?;
        proof.set_sensitive(true);
        self.owner_terminal = Some(Arc::new(owner_terminal::Binding {
            proof,
            session: self.session.clone(),
            selected: selected.iter().copied().map(Into::into).collect(),
            permits: tokio::sync::Semaphore::new(2),
        }));
        Ok(self)
    }

    async fn dial(&self, browser: Option<Browser>) -> Result<Channel> {
        let mut request: Request<()> = self.url.as_ref().into_client_request()?;
        let authorization = self.authorization.header(browser).await?;
        request
            .headers_mut()
            .insert(header::AUTHORIZATION, authorization);
        request
            .headers_mut()
            .insert(SESSION_HEADER, self.session.clone());
        // One-shot relays can select the stateless filesystem binding without
        // opening an extra publisher channel for discovery.
        request.headers_mut().insert(
            "x-ssmcp-mcp-version",
            HeaderValue::from_static(crate::proxy::mcp::MODERN),
        );
        offer_transfer(&mut request, self.transfer);
        if let Some(binding) = &self.owner_terminal {
            request
                .headers_mut()
                .insert(owner_terminal::OFFER, binding.proof.clone());
        }
        if let Some(name) = &self.publisher_name {
            request.headers_mut().insert(PUBLISHER_HEADER, name.clone());
        }
        let url = Url::parse(self.url.as_ref())?;
        let stream = connect_tls(&self.tls, &url, self.tunnel_connect.as_ref()).await?;
        // The TCP override never changes SNI or the logical TLS authority. Check
        // this exact connection before tungstenite can send Authorization.
        self.authorization
            .verify_tunnel_peer(stream.get_ref().1.peer_certificates(), browser)?;
        // Avoid reporting peer-provided response bodies or headers in diagnostics.
        let (channel, response) = timeout(IO_TIMEOUT,
            client_async_with_config(request, MaybeTlsStream::Rustls(stream), Some(super::websocket_config_for_chunk(super::LARGE_CHUNK_SIZE)))
        ).await?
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
                        Some("name-in-use") => PublisherConflict::NameInUse,
                        _ => PublisherConflict::Legacy,
                    }
                    .into()
                }
                tokio_tungstenite::tungstenite::Error::Http(response) => {
                    let status = response.status();
                    let detail = match status {
                        StatusCode::UNAUTHORIZED => ". Check that the credential is current and belongs to this connection",
                        StatusCode::FORBIDDEN => ". This account is not authorized to publish under the configured connection name",
                        _ => "",
                    };
                    format!("ssmcpd refused the tunnel with HTTP {status}{detail}").into()
                }
                other => other.to_string().into(),
            }
        })?;
        if self.owner_terminal.is_some()
            && owner_terminal::one(response.headers(), &owner_terminal::OFFER)
                != Some(&HeaderValue::from_static("v1"))
        {
            return Err(crate::client::windows_shells::OWNER_EXEC_REQUIRED.into());
        }
        let assigned = response
            .headers()
            .get(PUBLISHER_HEADER)
            .and_then(|header| header.to_str().ok())
            .filter(|name| crate::config::valid_publisher(name));
        if let Some(name) = &self.publisher_name
            && assigned != name.to_str().ok()
        {
            return Err("the relay did not acknowledge publisher_name".into());
        }
        Ok(Channel {
            socket: channel,
            codec: Codec::Raw,
            publisher_name: assigned.map(str::to_owned),
            desktop: self.desktop.as_ref().map(|status| status.connected()),
            #[cfg(target_os = "android")]
            _status: self.status.as_ref().map(|status| status.connected()),
        })
    }

    pub(crate) async fn run(
        self,
        browser: Option<Browser>,
        ready: impl FnOnce(Option<&str>),
    ) -> Result<()> {
        let _network_lifetime = NetworkLifetime(self.proxy.clone());
        let first = self.dial(browser).await?;
        ready(first.publisher_name.as_deref());

        let mut waiting = JoinSet::new();
        let mut waiting_handles: Vec<AbortHandle> = Vec::with_capacity(MAX_IDLE_CONNECTIONS);
        let mut active = JoinSet::new();
        waiting_handles.push(waiting.spawn(self.clone().connect_and_wait(Some(first))));
        for _ in 1..MIN_IDLE_CONNECTIONS {
            waiting_handles.push(waiting.spawn(self.clone().connect_and_wait(None)));
        }
        let mut authorization_check = interval_at(
            Instant::now() + Duration::from_millis(500),
            Duration::from_millis(500),
        );
        let scale_down = sleep(IDLE_SCALE_DOWN_AFTER);
        tokio::pin!(scale_down);
        let mut scale_down_armed = false;
        loop {
            tokio::select! {
                _ = authorization_check.tick() => {
                    if let Err(error) = self.authorization.check_active() {
                        waiting.abort_all();
                        active.abort_all();
                        while waiting.join_next().await.is_some() {}
                        while active.join_next().await.is_some() {}
                        return Err(error);
                    }
                }
                _ = &mut scale_down, if scale_down_armed => {
                    scale_down_armed = false;
                    if active.is_empty() {
                        waiting_handles.retain(|handle| !handle.is_finished());
                        if waiting_handles.len() > MIN_IDLE_CONNECTIONS {
                            for handle in waiting_handles.drain(MIN_IDLE_CONNECTIONS..) {
                                handle.abort();
                            }
                        }
                    }
                }
                Some(result) = waiting.join_next() => {
                    let channel = match result {
                        Ok(channel) => channel,
                        Err(error) if error.is_cancelled() => {
                            waiting_handles.retain(|handle| !handle.is_finished());
                            continue;
                        }
                        Err(error) => return Err(error.into()),
                    };
                    if active.len() < MAX_CONNECTIONS {
                        let proxy = self.proxy.clone();
                        let owner_terminal = self.owner_terminal.clone();
                        #[cfg(target_os = "android")]
                        let meter = self.status.as_ref().and_then(|s| s.payload_meter());
                        active.spawn(async move {
                            let Channel { socket, codec, desktop: _desktop, .. } = channel;
                            #[cfg(target_os = "android")]
                            let _status = channel._status;
                            let (local, tunnel) = duplex(codec.capacity());
                            #[cfg(target_os = "android")]
                            let bridge = super::bridge_with_meter(socket, tunnel, codec, None, meter);
                            #[cfg(not(target_os = "android"))]
                            let bridge = super::bridge_with_codec(socket, tunnel, codec);
                            tokio::select! {
                                result = bridge => result,
                                result = async {
                                    proxy.serve_terminal_bound(local, owner_terminal).await?;
                                    // Let the bridge drain the HTTP response after the connection closes.
                                    std::future::pending().await
                                } => result,
                            }
                        });
                    }
                    scale_down_armed = false;
                    waiting_handles.retain(|handle| !handle.is_finished());
                    let target = desired_idle_connections(active.len());
                    while waiting_handles.len() < target {
                        waiting_handles.push(waiting.spawn(self.clone().connect_and_wait(None)));
                    }
                }
                Some(result) = active.join_next() => {
                    if let Err(error) = result? {
                        eprintln!("ssmcp stream {}: {error}", self.relay_authority());
                    }
                    if active.is_empty() {
                        waiting_handles.retain(|handle| !handle.is_finished());
                        if waiting_handles.len() > MIN_IDLE_CONNECTIONS {
                            scale_down.as_mut().reset(Instant::now() + IDLE_SCALE_DOWN_AFTER);
                            scale_down_armed = true;
                        }
                    }
                }
            }
        }
    }

    async fn connect_and_wait(self, mut initial: Option<Channel>) -> Channel {
        let mut failures = 0u32;
        loop {
            let connected = match initial.take() {
                Some(channel) => Ok(channel),
                None => self.dial(None).await,
            };
            let connected_at = Instant::now();
            let was_connected = connected.is_ok();
            let result = match connected {
                Ok(channel) => wait_for_start(channel, self.transfer.compression).await,
                Err(error) => Err(error),
            };
            match result {
                Ok(channel) => return channel,
                Err(error) => {
                    let was_healthy =
                        was_connected && connected_at.elapsed() >= HEALTHY_CONNECTION_MIN_AGE;
                    if was_healthy {
                        failures = 0;
                    }
                    let is_conflict = error_is_publisher_conflict(error.as_ref());
                    let base = reconnect_base_delay(was_healthy, is_conflict, failures);
                    // Spread concurrent idle-channel reconnects across a wider window to avoid thundering herds.
                    let mut jitter = [0u8; 4];
                    let random_u32 = ring::rand::SecureRandom::fill(
                        &ring::rand::SystemRandom::new(),
                        &mut jitter,
                    )
                    .map(|()| u32::from_le_bytes(jitter))
                    .unwrap_or(0);
                    let delay = reconnect_delay(base, is_conflict, random_u32);
                    failures = failures.saturating_add(1);
                    if is_conflict {
                        eprintln!(
                            "ssmcp tunnel {}: {error}; backing off conflict retry for {:.1} seconds",
                            self.relay_authority(),
                            delay.as_secs_f32()
                        );
                    } else {
                        eprintln!(
                            "ssmcp tunnel {}: {error}; reconnecting in {:.1} seconds",
                            self.relay_authority(),
                            delay.as_secs_f32()
                        );
                    }
                    sleep(delay).await;
                }
            }
        }
    }
}

async fn wait_for_start(mut channel: Channel, compression: Compression) -> Result<Channel> {
    let mut ping = interval_at(Instant::now() + PING_INTERVAL, PING_INTERVAL);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let peer_deadline = sleep(PEER_TIMEOUT);
    tokio::pin!(peer_deadline);
    loop {
        tokio::select! {
            frame = channel.socket.next() => {
                peer_deadline.as_mut().reset(Instant::now() + PEER_TIMEOUT);
                match frame.transpose()? {
                    Some(Message::Text(message)) => {
                        if let Some(codec) = Codec::from_start_message(message.as_ref()) {
                            if codec.is_lz4() && compression != Compression::Auto {
                                continue;
                            }
                            channel.codec = codec;
                            return Ok(channel);
                        }
                    }
                    Some(Message::Ping(_)) => timeout(WRITE_TIMEOUT, channel.socket.flush()).await??,
                    Some(Message::Pong(_)) => {},
                    _ => return Err("idle tunnel closed before assignment".into()),
                }
            }
            _ = ping.tick() => {
                timeout(WRITE_TIMEOUT, channel.socket.send(Message::Ping(Default::default()))).await??;
            }
            _ = &mut peer_deadline => return Err("tunnel peer timed out".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_delay_spreads_normal_and_caps_conflict_jitter() {
        assert_eq!(
            reconnect_delay(RETRY_DELAY, false, 0),
            Duration::from_secs(2)
        );
        assert_eq!(
            reconnect_delay(RETRY_DELAY, false, 1_999),
            Duration::from_millis(3_999)
        );
        assert_eq!(
            reconnect_delay(RETRY_DELAY, false, 2_000),
            Duration::from_secs(2)
        );
        assert_eq!(
            reconnect_delay(Duration::from_secs(4), false, 3_500),
            Duration::from_millis(7_500)
        );
        assert_eq!(
            reconnect_delay(CONFLICT_RETRY_DELAY, true, 0),
            Duration::from_secs(120)
        );
        assert_eq!(
            reconnect_delay(CONFLICT_RETRY_DELAY, true, 29_999),
            Duration::from_millis(149_999)
        );
        assert_eq!(
            reconnect_delay(CONFLICT_RETRY_DELAY, true, 30_000),
            Duration::from_secs(120)
        );
    }

    #[test]
    fn healthy_idle_disconnect_reconnects_quickly_before_backing_off() {
        assert_eq!(
            reconnect_base_delay(true, false, 0),
            HEALTHY_RECONNECT_DELAY
        );
        assert_eq!(
            reconnect_delay(reconnect_base_delay(true, false, 0), false, 50),
            Duration::from_millis(150)
        );
        assert_eq!(reconnect_base_delay(false, false, 0), RETRY_DELAY);
        assert_eq!(
            reconnect_base_delay(false, false, 1),
            Duration::from_secs(4)
        );
        assert_eq!(reconnect_base_delay(true, true, 0), CONFLICT_RETRY_DELAY);
    }

    #[test]
    fn transfer_settings_select_independent_tunnel_offers() {
        use crate::config::Config;
        let path = std::path::Path::new("config.toml");
        for (input, lz4, streaming) in [
            ("", true, true),
            (
                include_str!("../../examples/modular.d/30-transfer.toml"),
                true,
                true,
            ),
            ("[transfer]\ncompression = 'off'", false, true),
            ("[transfer]\nstreaming_sha256 = false", true, false),
            (
                "[transfer]\ncompression = 'off'\nstreaming_sha256 = false",
                false,
                false,
            ),
        ] {
            let config = Config::parse(path, input).unwrap();
            let (_, host) = config
                .resolve_publisher(path, "alice@example.test")
                .unwrap();
            let mut request = Request::new(());
            offer_transfer(&mut request, host.transfer);
            assert_eq!(request.headers().contains_key(compression::HEADER), lz4);
            assert_eq!(
                request.headers().contains_key("x-ssmcp-stream-sha256"),
                streaming
            );
        }
        for bad in [
            "compression = 'zstd'",
            "streaming_sha256 = 'off'",
            "unknown = true",
        ] {
            assert!(Config::parse(path, &format!("[transfer]\n{bad}")).is_err());
        }
    }

    #[test]
    fn reconnect_delay_grows_and_stays_bounded() {
        let delays: Vec<_> = (0..8)
            .map(|failures| retry_delay(failures).as_secs())
            .collect();
        assert_eq!(delays, [2, 4, 8, 15, 15, 15, 15, 15]);
        assert_eq!(retry_delay(u32::MAX), Duration::from_secs(15));
        assert_eq!(CONFLICT_RETRY_DELAY, Duration::from_secs(120));
        assert!(error_is_publisher_conflict(&PublisherConflict::NameInUse));
        assert!(error_is_publisher_conflict(
            &PublisherConflict::AccountLimit
        ));
        assert!(error_is_publisher_conflict(&PublisherConflict::Legacy));
        let wrapped = std::io::Error::other(PublisherConflict::NameInUse.to_string());
        assert!(error_is_publisher_conflict(&wrapped));
        let plain = std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout");
        assert!(!error_is_publisher_conflict(&plain));
        assert!(error_is_publisher_conflict(
            &PublisherConflict::AccountLimit
        ));
        assert!(!error_is_publisher_conflict(&std::io::Error::other(
            "timeout"
        )));
    }

    #[test]
    fn idle_pool_scales_with_active_channels_within_bounds() {
        assert_eq!(desired_idle_connections(0), MIN_IDLE_CONNECTIONS);
        assert_eq!(desired_idle_connections(1), MIN_IDLE_CONNECTIONS + 1);
        assert_eq!(
            desired_idle_connections(MAX_IDLE_CONNECTIONS - MIN_IDLE_CONNECTIONS),
            MAX_IDLE_CONNECTIONS
        );
        assert_eq!(desired_idle_connections(64), MAX_IDLE_CONNECTIONS);
        assert_eq!(desired_idle_connections(usize::MAX), MAX_IDLE_CONNECTIONS);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod interface_fallback_tests {
    use super::{is_interface_fallback_error, parse_default_route_uplinks};

    #[test]
    fn picks_lowest_metric_non_virtual_default_route() {
        let table = "\
Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT
Mihomo\t00000000\t00000000\t0001\t0\t0\t0\t00000000\t0\t0\t0
tun0\t00000000\t0100000A\t0003\t0\t0\t5\t00000000\t0\t0\t0
wlan1\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0
enp58s0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0
wlan0\t00000000\t0101A8C0\t0003\t0\t0\t50\t00000000\t0\t0\t0
";
        let uplinks = parse_default_route_uplinks(table, "wlan0");
        assert_eq!(
            uplinks,
            vec![(100, "enp58s0".to_string()), (600, "wlan1".to_string())]
        );
    }

    #[test]
    fn recognizes_enodev_and_unreachable_as_fallback_errors() {
        for code in [19, 100, 101, 113] {
            assert!(is_interface_fallback_error(
                &std::io::Error::from_raw_os_error(code)
            ));
        }
        assert!(!is_interface_fallback_error(
            &std::io::Error::from_raw_os_error(111)
        ));
    }
}
