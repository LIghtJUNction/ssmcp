pub(crate) mod cli;
mod export;
mod filesystem;
mod local;
pub(crate) mod mcp;
pub(crate) mod network;
mod shell;
mod stdio;
mod transfer;
pub(crate) use shell::{ReadFile, render_read};
pub(crate) use transfer::byte_range;

use axum::{
    body::Body,
    extract::Request,
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, Version, header},
    response::{IntoResponse, Response},
};
use hyper::{
    body::{Body as HttpBody, Frame, SizeHint},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::{TokioExecutor, TokioIo, TokioTimer},
};
use std::{
    convert::Infallible,
    pin::Pin,
    sync::{Arc, RwLock},
    task::{Context, Poll},
    time::Duration,
};
use tokio::{io::DuplexStream, sync::Semaphore};

use crate::{
    Result,
    config::{Mount, Mounts},
    tunnel::{RELAY_HOST, RELAY_ORIGIN},
};

pub(crate) const MOUNT_CATALOG_MEDIA_TYPE: &str = "application/vnd.ssmcp.mounts+json";
pub(crate) const INTERNAL_FILESYSTEM_ENDPOINT: &str = "/_/fs";

pub(crate) struct Proxy {
    mounts: Mounts,
    export_slots: Arc<Semaphore>,
    shell_sessions: Arc<shell::Sessions>,
    filesystem: Arc<tokio::sync::Mutex<shell::Shell>>,
    transports: Arc<Transports>,
}

struct Transports {
    transfers: Arc<transfer::Transfers>,
    network: Arc<network::State>,
    stdio: stdio::Sessions,
    cli_permits: Semaphore,
    client: Client<HttpConnector, Body>,
}

impl Proxy {
    fn new(mounts: Mounts) -> Arc<Self> {
        let mut connector = HttpConnector::new();
        connector.set_connect_timeout(Some(Duration::from_secs(5)));
        let proxy = Arc::new(Self {
            mounts,
            export_slots: export::slots(),
            shell_sessions: Arc::new(shell::Sessions::new()),
            filesystem: Arc::new(tokio::sync::Mutex::new(shell::Shell::new("/".into()))),
            transports: Arc::new(Transports {
                transfers: transfer::Transfers::new(),
                network: network::State::new(),
                stdio: stdio::Sessions::new(),
                cli_permits: Semaphore::new(cli::CONCURRENT_COMMANDS),
                client: Client::builder(TokioExecutor::new()).build(connector),
            }),
        });
        shell::expire_sessions(Arc::downgrade(&proxy.shell_sessions));
        proxy
    }

    pub(crate) fn empty_meta() -> Arc<Self> {
        Self::new(Mounts::from([("/".to_owned(), Mount::Directory)]))
    }

    pub(crate) fn has_meta_session(&self, owner: &str, headers: &HeaderMap) -> bool {
        self.shell_sessions.contains(owner, headers)
    }

    pub(crate) fn touch_meta_session(
        &self,
        owner: &str,
        endpoint: &str,
        headers: &HeaderMap,
    ) -> bool {
        self.shell_sessions.touch(owner, endpoint, headers)
    }

    pub(crate) async fn serve_catalog(
        self: &Arc<Self>,
        owner: &str,
        request: Request,
        mounts: Arc<Mounts>,
    ) -> Response {
        self.shell_sessions
            .forward(self, owner, request, Some(&mounts))
            .await
    }
}

pub(crate) struct PublisherProxy {
    current: RwLock<Arc<Proxy>>,
    #[cfg(target_os = "linux")]
    mcpfs_changes: tokio::sync::watch::Sender<Option<std::path::PathBuf>>,
}

impl PublisherProxy {
    pub(crate) fn new(mounts: Mounts) -> Arc<Self> {
        Arc::new(Self {
            current: RwLock::new(Proxy::new(mounts)),
            #[cfg(target_os = "linux")]
            mcpfs_changes: tokio::sync::watch::channel(None).0,
        })
    }

    pub(crate) fn replace_mounts(&self, mounts: Mounts) {
        let mut current = self.current.write().expect("publisher proxy lock");
        let proxy = Arc::new(Proxy {
            mounts,
            export_slots: export::slots(),
            shell_sessions: Arc::clone(&current.shell_sessions),
            filesystem: Arc::clone(&current.filesystem),
            transports: Arc::clone(&current.transports),
        });
        proxy.transports.stdio.retain_mounts(&proxy.mounts);
        current.export_slots.close();
        proxy.transports.transfers.invalidate();
        proxy.transports.network.invalidate();
        let previous = std::mem::replace(&mut *current, proxy);
        drop(current);
        drop(previous);
        #[cfg(target_os = "linux")]
        self.mcpfs_changes.send_modify(|_| {});
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn set_mcpfs_directory(&self, directory: Option<std::path::PathBuf>) {
        self.mcpfs_changes.send_replace(directory);
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn mcpfs_changes(&self) -> tokio::sync::watch::Receiver<Option<std::path::PathBuf>> {
        self.mcpfs_changes.subscribe()
    }

    /// Run the same absolute-path filesystem operation used by the online shell.
    pub(crate) async fn filesystem(self: &Arc<Self>, command: &str) -> Result<serde_json::Value> {
        let proxy = Arc::clone(&self.current.read().expect("publisher proxy lock"));
        let mut filesystem = proxy.filesystem.lock().await;
        filesystem.run(&proxy, command, None).await
    }

    pub(crate) fn invalidate_network(&self) {
        self.current
            .read()
            .expect("publisher proxy lock")
            .transports
            .network
            .invalidate();
    }

    pub(crate) fn configure_network(&self, connection: network::RelayConnection) {
        self.current
            .read()
            .expect("publisher proxy lock")
            .transports
            .network
            .configure(connection);
    }

    #[allow(dead_code)]
    pub(crate) async fn serve(self: Arc<Self>, stream: DuplexStream) -> Result<()> {
        self.serve_terminal_bound(stream, None).await
    }

    pub(crate) async fn serve_local<S>(
        self: Arc<Self>,
        stream: S,
        auth: Arc<LocalAuth>,
    ) -> Result<()>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let service = service_fn(move |request| {
            let proxy = Arc::clone(&self.current.read().expect("publisher proxy lock"));
            let auth = Arc::clone(&auth);
            async move {
                let request = request.map(Body::new);
                let reply = forward_local(&proxy, request, &auth).await;
                let (parts, body) = reply.into_parts();
                Ok::<_, Infallible>(hyper::Response::from_parts(
                    parts,
                    PublishedBody {
                        body,
                        _proxy: proxy,
                    },
                ))
            }
        });
        http1::Builder::new()
            .half_close(true)
            .timer(TokioTimer::new())
            .header_read_timeout(Some(Duration::from_secs(30)))
            .serve_connection(TokioIo::new(stream), service)
            .await?;
        Ok(())
    }

    pub(crate) async fn serve_terminal_bound(
        self: Arc<Self>,
        stream: DuplexStream,
        owner_terminal: Option<Arc<crate::tunnel::owner_terminal::Binding>>,
    ) -> Result<()> {
        let service = service_fn(move |request| {
            // Keep one generation for the request, including the lifetime of its response body.
            let proxy = Arc::clone(&self.current.read().expect("publisher proxy lock"));
            let owner_terminal = owner_terminal.clone();
            async move {
                let request = request.map(Body::new);
                let reply = if request.uri().path() == crate::tunnel::owner_terminal::PRIVATE {
                    crate::tunnel::owner_terminal::handle(owner_terminal.as_deref(), request).await
                } else {
                    forward(&proxy, request).await
                };
                let (parts, body) = reply.into_parts();
                Ok::<_, Infallible>(hyper::Response::from_parts(
                    parts,
                    PublishedBody {
                        body,
                        _proxy: proxy,
                    },
                ))
            }
        });
        http1::Builder::new()
            .half_close(true)
            .timer(TokioTimer::new())
            .header_read_timeout(None)
            .serve_connection(TokioIo::new(stream), service)
            .with_upgrades()
            .await?;
        Ok(())
    }
}

struct PublishedBody {
    body: Body,
    _proxy: Arc<Proxy>,
}

impl HttpBody for PublishedBody {
    type Data = <Body as HttpBody>::Data;
    type Error = <Body as HttpBody>::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<std::result::Result<Frame<Self::Data>, Self::Error>>> {
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

pub(crate) fn strip_hop_headers(headers: &mut HeaderMap) {
    let connection_headers: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect();
    for name in connection_headers {
        headers.remove(name);
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
}

fn with_query(upstream: &Uri, query: &str) -> std::result::Result<Uri, axum::http::Error> {
    Uri::builder()
        .scheme("http")
        .authority(
            upstream
                .authority()
                .expect("validated upstream authority")
                .clone(),
        )
        .path_and_query(format!("{}?{query}", upstream.path()))
        .build()
}

// This catalog is generated before mount dispatch, including when an external
// MCP occupies `/`. Never infer a mount's security boundary from tool output.
fn mount_catalog(proxy: &Proxy) -> serde_json::Value {
    let entries: Vec<_> = proxy
        .mounts
        .iter()
        .filter(|(_, mount)| !matches!(mount.unrestricted(), Mount::Native(native) if native.temporary_unavailable()))
        .map(|(path, mount)| {
            let mut info = match mount.unrestricted() {
                Mount::Native(native) => native
                    .info("")
                    .ok()
                    .and_then(|info| serde_json::to_value(info).ok())
                    .unwrap_or_else(|| {
                        filesystem::node(
                            path,
                            if native.is_directory() {
                                "directory"
                            } else {
                                "file"
                            },
                            0,
                        )
                    }),
                _ => filesystem::node(path, "directory", 0o555),
            };
            info["path"] = serde_json::json!(path);
            let mode = filesystem::bits(&info).unwrap_or(0) & mount.mode();
            info["mode"] = serde_json::json!(format!("{mode:04o}"));
            info
        })
        .collect();
    serde_json::json!({"version":2,"filesystem_endpoint":INTERNAL_FILESYSTEM_ENDPOINT,"protocolVersions":mcp::versions(),"entries":entries})
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LocalAuth {
    pub(crate) token: Option<String>,
    pub(crate) check_origin: bool,
}

fn single_header(
    headers: &axum::http::HeaderMap,
    name: header::HeaderName,
) -> std::result::Result<Option<&str>, ()> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(());
    }
    first.to_str().map(Some).map_err(|_| ())
}

fn is_loopback_host(host: &str) -> bool {
    let host = host.trim();
    if let Some(rest) = host.strip_prefix('[') {
        let Some((addr, tail)) = rest.split_once(']') else {
            return false;
        };
        if !tail.is_empty() && !tail.starts_with(':') {
            return false;
        }
        return addr
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    }
    let name = host.split_once(':').map_or(host, |(name, _)| name);
    name.eq_ignore_ascii_case("localhost")
        || name
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn is_loopback_origin(origin: &str) -> bool {
    let Ok(url) = url::Url::parse(origin) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    match url.host_str() {
        Some(host) => is_loopback_host(host),
        None => false,
    }
}

async fn forward_local(proxy: &Arc<Proxy>, request: Request, auth: &LocalAuth) -> Response {
    if let Some(expected) = &auth.token {
        let authorized = single_header(request.headers(), header::AUTHORIZATION)
            .ok()
            .flatten()
            .and_then(|value| value.strip_prefix("Bearer "))
            .is_some_and(|actual| crate::constant_time_eq(actual.as_bytes(), expected.as_bytes()));
        if !authorized {
            return (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Bearer")],
            )
                .into_response();
        }
    }
    if auth.check_origin {
        match single_header(request.headers(), header::ORIGIN) {
            Ok(Some(origin)) if !is_loopback_origin(origin) => {
                return StatusCode::FORBIDDEN.into_response();
            }
            Err(()) => return StatusCode::FORBIDDEN.into_response(),
            Ok(_) => {}
        }
        match single_header(request.headers(), header::HOST) {
            Ok(Some(host)) if !is_loopback_host(host) => {
                return StatusCode::FORBIDDEN.into_response();
            }
            Err(()) => return StatusCode::FORBIDDEN.into_response(),
            Ok(_) => {}
        }
    }
    let path = request.uri().path();
    if path != "/" && path != crate::tunnel::MCP_ROOT {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !matches!(
        *request.method(),
        Method::GET | Method::POST | Method::DELETE
    ) {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "GET, POST, DELETE")],
        )
            .into_response();
    }
    proxy.shell_sessions.forward_local(proxy, request).await
}

async fn forward(proxy: &Arc<Proxy>, request: Request) -> Response {
    let mut hosts = request.headers().get_all(header::HOST).iter();
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    let origin = origins.next();
    if hosts.next().is_none_or(|host| host != RELAY_HOST)
        || hosts.next().is_some()
        || origin.is_some_and(|origin| origin != RELAY_ORIGIN)
        || origins.next().is_some()
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if matches!(request.uri().path(), export::ENDPOINT | export::ACTION) {
        return export::forward(proxy, request).await;
    }
    if request.uri().path().starts_with("/_/network/") {
        return network::forward(proxy, request).await;
    }
    if request.uri().path() == transfer::ENDPOINT
        || request.uri().path().starts_with("/_/transfer/")
    {
        return transfer::forward(proxy, request).await;
    }
    if request.uri() == INTERNAL_FILESYSTEM_ENDPOINT {
        return proxy.shell_sessions.forward_internal(proxy, request).await;
    }
    if request.method() == Method::OPTIONS && request.uri() == "/" {
        if request
            .headers()
            .get(header::ACCEPT)
            .is_some_and(|value| value == MOUNT_CATALOG_MEDIA_TYPE)
        {
            return (
                [(header::CONTENT_TYPE, MOUNT_CATALOG_MEDIA_TYPE)],
                mount_catalog(proxy).to_string(),
            )
                .into_response();
        }
        return proxy
            .mounts
            .iter()
            .filter(|(_, mount)| !matches!(mount.unrestricted(), Mount::Native(native) if native.temporary_unavailable()))
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>()
            .join("\n")
            .into_response();
    }
    if !matches!(
        *request.method(),
        Method::GET | Method::POST | Method::DELETE
    ) {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "GET, POST, DELETE")],
        )
            .into_response();
    }
    let Some(mount) = proxy.mounts.get(request.uri().path()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // Every exposed directory is served by the same shell. The provider's raw
    // JSON-RPC transport is private and cannot bypass per-file execution checks.
    if !matches!(mount.unrestricted(),Mount::Native(native) if !native.is_directory()) {
        return proxy.shell_sessions.forward(proxy, "", request, None).await;
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn upstream(transports: &Transports, mount: &Mount, mut request: Request) -> Response {
    let mount = match mount.resolve() {
        Ok(mount) => mount,
        Err(error) => {
            eprintln!("ssmcp: cannot load mount {}: {error}", request.uri().path());
            return StatusCode::BAD_GATEWAY.into_response();
        }
    };
    let (upstream, upstream_headers) = match mount {
        Mount::Http { uri, headers } => (uri, headers),
        Mount::Stdio(config) => return transports.stdio.forward(config, request).await,
        Mount::Directory | Mount::Native(_) | Mount::Network(_) => {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        Mount::Imported(_) | Mount::Mode { .. } => {
            unreachable!("resolved resource wrapper")
        }
    };
    let upstream_uri = match request.uri().query() {
        Some(query) => match with_query(upstream, query) {
            Ok(uri) => uri,
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        },
        None => upstream.clone(),
    };
    let rewrite_origin = request.headers().contains_key(header::ORIGIN);
    *request.uri_mut() = upstream_uri;
    *request.version_mut() = Version::HTTP_11;
    let headers = request.headers_mut();
    strip_hop_headers(headers);
    headers.remove(header::HOST);
    if rewrite_origin {
        let origin = HeaderValue::from_str(&format!(
            "http://{}",
            upstream.authority().expect("validated upstream authority")
        ));
        match origin {
            Ok(origin) => headers.insert(header::ORIGIN, origin),
            Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
        };
    }

    headers.extend(upstream_headers.clone());

    match transports.client.request(request).await {
        Ok(response) => {
            let (mut parts, body) = response.into_parts();
            strip_hop_headers(&mut parts.headers);
            Response::from_parts(parts, Body::new(body))
        }
        Err(error) => {
            eprintln!("ssmcp upstream {upstream}: {error}");
            StatusCode::BAD_GATEWAY.into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt, duplex},
        net::TcpListener,
        sync::Notify,
        time::timeout,
    };

    fn options_request(accept: Option<&str>) -> Request {
        let mut builder = Request::builder()
            .method(Method::OPTIONS)
            .uri("/")
            .header(header::HOST, RELAY_HOST);
        if let Some(accept) = accept {
            builder = builder.header(header::ACCEPT, accept);
        }
        builder.body(Body::empty()).unwrap()
    }

    #[tokio::test]
    async fn publisher_http_connection_survives_31_seconds_idle() {
        let (peer, stream) = duplex(64 * 1024);
        let proxy = PublisherProxy::new(Mounts::new());
        let mut serving = tokio::spawn(proxy.serve(stream));
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(peer))
            .await
            .unwrap();
        let driver = tokio::spawn(connection);

        for request in 0..2 {
            let response = timeout(
                Duration::from_secs(2),
                sender.send_request(options_request(Some(MOUNT_CATALOG_MEDIA_TYPE))),
            )
            .await
            .expect("publisher request stalled")
            .expect("the same publisher HTTP connection must remain reusable");
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.headers()[header::CONTENT_TYPE],
                MOUNT_CATALOG_MEDIA_TYPE
            );
            let body = timeout(
                Duration::from_secs(2),
                to_bytes(Body::new(response.into_body()), 64 * 1024),
            )
            .await
            .expect("publisher response stalled")
            .unwrap();
            assert!(!body.is_empty());

            if request == 0 {
                // Exercise the real PublisherProxy server after a completed
                // response, without opening another connection or sending HTTP
                // bytes during Hyper's default 30-second header timeout.
                tokio::select! {
                    biased;
                    result = &mut serving => {
                        panic!("publisher closed an idle reusable HTTP connection: {result:?}");
                    }
                    _ = tokio::time::sleep(Duration::from_secs(31)) => {}
                }
            }
        }

        drop(sender);
        timeout(Duration::from_secs(2), driver)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        timeout(Duration::from_secs(2), serving)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn mount_catalog_uses_publisher_types_even_with_an_external_root() {
        use crate::config::native::NativeMount;
        let directory =
            std::env::temp_dir().join(format!("ssmcp-catalog-{}", mcp::new_id().unwrap()));
        std::fs::create_dir_all(&directory).unwrap();
        let file = directory.join("private-note.txt");
        std::fs::write(&file, "private contents").unwrap();
        let proxy = Proxy::new(Mounts::from([
            (
                "/".into(),
                Mount::Http {
                    uri: "http://127.0.0.1:9/untrusted-root".parse().unwrap(),
                    headers: HeaderMap::new(),
                },
            ),
            (
                "/docs".into(),
                Mount::Native(Arc::new(NativeMount::open_auto(&directory).unwrap()))
                    .with_mode(0o555),
            ),
            (
                "/note".into(),
                Mount::Native(Arc::new(NativeMount::open(&file, false, false).unwrap())),
            ),
            ("/folder".into(), Mount::Directory.with_mode(0o555)),
            ("/skills".into(), Mount::Directory),
            (
                "/tool".into(),
                Mount::Native(Arc::new(NativeMount::open_auto(&file).unwrap())).with_mode(0o400),
            ),
        ]));
        let response = forward(&proxy, options_request(Some(MOUNT_CATALOG_MEDIA_TYPE))).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            MOUNT_CATALOG_MEDIA_TYPE
        );
        let bytes = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["filesystem_endpoint"], INTERNAL_FILESYSTEM_ENDPOINT);
        assert_eq!(body["version"], 2);
        let entries = body["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 6);
        for entry in entries {
            assert!(matches!(entry["kind"].as_str(), Some("file" | "directory")));
            assert!(entry["mode"].as_str().is_some_and(|mode| mode.len() == 4));
            assert!(entry.get("resourceType").is_none());
        }
        assert_eq!(
            entries
                .iter()
                .find(|entry| entry["path"] == "/tool")
                .unwrap()["kind"],
            "file"
        );
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(!text.contains(directory.to_str().unwrap()));
        assert!(!text.contains("private contents"));
        assert!(!text.contains("untrusted-root"));
        drop(proxy);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn mount_catalog_preserves_legacy_options_text() {
        let scratch = crate::config::native::tests::Scratch::new();
        let proxy = Proxy::new(Mounts::from([
            ("/".into(), Mount::Native(Arc::new(scratch.mount(false)))),
            ("/folder".into(), Mount::Directory),
        ]));
        for accept in [None, Some("application/json")] {
            let response = forward(&proxy, options_request(accept)).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.headers()[header::CONTENT_TYPE],
                "text/plain; charset=utf-8"
            );
            let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
            assert_eq!(&bytes[..], b"/\n/folder");
        }
    }

    fn publisher_rpc_request(
        endpoint: &str,
        session: Option<&HeaderValue>,
        method: &str,
        params: serde_json::Value,
    ) -> Request {
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(endpoint)
            .header(header::HOST, RELAY_HOST)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(session) = session {
            builder = builder.header("Mcp-Session-Id", session);
        }
        builder
            .body(Body::from(
                serde_json::json!({
                    "jsonrpc":"2.0", "id":1, "method":method, "params":params
                })
                .to_string(),
            ))
            .unwrap()
    }

    #[tokio::test]
    async fn internal_meta_keeps_its_endpoint_and_uses_the_virtual_root() {
        use crate::config::native::NativeMount;
        let directory = std::env::temp_dir().join(format!(
            "ssmcp-internal-filesystem-{}",
            mcp::new_id().unwrap()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("note.txt"), "internal file").unwrap();
        let proxy = Proxy::new(Mounts::from([
            ("/".into(), Mount::Directory),
            (
                "/docs".into(),
                Mount::Native(Arc::new(
                    NativeMount::open(&directory, true, false).unwrap(),
                )),
            ),
        ]));
        let init = forward(
            &proxy,
            publisher_rpc_request(
                INTERNAL_FILESYSTEM_ENDPOINT,
                None,
                "initialize",
                serde_json::json!({"protocolVersion":mcp::PROTOCOLS[0]}),
            ),
        )
        .await;
        assert_eq!(init.status(), StatusCode::OK);
        let session = init.headers()["Mcp-Session-Id"].clone();
        let init_body = to_bytes(init.into_body(), 16 * 1024).await.unwrap();
        let init_body: serde_json::Value = serde_json::from_slice(&init_body).unwrap();
        assert_eq!(
            init_body["result"]["serverInfo"]["name"],
            "ssmcp-filesystem"
        );
        assert_eq!(init_body["result"]["serverInfo"], mcp::server_info(true));
        for version in ["2025-06-18", "2025-03-26"] {
            let response = forward(
                &proxy,
                publisher_rpc_request(
                    INTERNAL_FILESYSTEM_ENDPOINT,
                    None,
                    "initialize",
                    serde_json::json!({"protocolVersion": version}),
                ),
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK);
            let value: serde_json::Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 16 * 1024).await.unwrap())
                    .unwrap();
            assert_eq!(value["result"]["protocolVersion"], version);
            assert_eq!(value["result"]["serverInfo"], mcp::server_info(false));
        }
        for command in ["ls /", "read /docs/note.txt"] {
            let response = forward(
                &proxy,
                publisher_rpc_request(
                    INTERNAL_FILESYSTEM_ENDPOINT,
                    Some(&session),
                    "tools/call",
                    serde_json::json!({"name":"shell", "arguments":{"command":command}}),
                ),
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_ne!(body["result"]["isError"], true, "{body}");
            if command == "ls /" {
                assert_eq!(body["result"]["structuredContent"]["path"], "/");
                assert!(
                    body["result"]["structuredContent"]["entries"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|entry| entry["path"] == "/docs")
                );
            } else {
                assert_eq!(body["result"]["structuredContent"]["text"], "internal file");
            }
            assert!(
                !String::from_utf8(bytes.to_vec())
                    .unwrap()
                    .contains(directory.to_str().unwrap())
            );
        }
        // A configuration reload shares the session registry. A newly exposed
        // public Meta root must still reject private internal sessions, and vice versa.
        let public_root = Arc::new(Proxy {
            mounts: Mounts::from([("/".into(), Mount::Directory)]),
            export_slots: export::slots(),
            shell_sessions: Arc::clone(&proxy.shell_sessions),
            filesystem: Arc::clone(&proxy.filesystem),
            transports: Arc::clone(&proxy.transports),
        });
        assert_eq!(
            forward(
                &public_root,
                publisher_rpc_request(
                    "/",
                    Some(&session),
                    "tools/call",
                    serde_json::json!({"name":"shell", "arguments":{"command":"ls /"}})
                )
            )
            .await
            .status(),
            StatusCode::NOT_FOUND
        );
        let public_init = forward(
            &public_root,
            publisher_rpc_request(
                "/",
                None,
                "initialize",
                serde_json::json!({"protocolVersion":mcp::PROTOCOLS[0]}),
            ),
        )
        .await;
        assert_eq!(public_init.status(), StatusCode::OK);
        let public_session = public_init.headers()["Mcp-Session-Id"].clone();
        assert_eq!(
            forward(
                &public_root,
                publisher_rpc_request(
                    INTERNAL_FILESYSTEM_ENDPOINT,
                    Some(&public_session),
                    "tools/call",
                    serde_json::json!({"name":"shell", "arguments":{"command":"ls /"}})
                )
            )
            .await
            .status(),
            StatusCode::NOT_FOUND
        );
        let deletion = Request::builder()
            .method(Method::DELETE)
            .uri(INTERNAL_FILESYSTEM_ENDPOINT)
            .header(header::HOST, RELAY_HOST)
            .header("Mcp-Session-Id", &session)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            forward(&proxy, deletion).await.status(),
            StatusCode::NO_CONTENT
        );
        drop(public_root);
        drop(proxy);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn internal_meta_can_list_a_root_with_only_an_external_mcp() {
        let proxy = Proxy::new(Mounts::from([("/".into(), Mount::Directory)]));
        let init = forward(
            &proxy,
            publisher_rpc_request(
                INTERNAL_FILESYSTEM_ENDPOINT,
                None,
                "initialize",
                serde_json::json!({"protocolVersion":mcp::PROTOCOLS[0]}),
            ),
        )
        .await;
        let session = init.headers()["Mcp-Session-Id"].clone();
        let response = forward(
            &proxy,
            publisher_rpc_request(
                INTERNAL_FILESYSTEM_ENDPOINT,
                Some(&session),
                "tools/call",
                serde_json::json!({"name":"shell", "arguments":{"command":"ls /"}}),
            ),
        )
        .await;
        let body = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_ne!(body["result"]["isError"], true, "{body}");
        assert_eq!(body["result"]["structuredContent"]["path"], "/");
        assert!(body["result"]["structuredContent"]["entries"].is_array());
    }

    #[tokio::test]
    async fn publisher_finishes_response_after_request_half_close() {
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_uri = format!("http://{}/", listener.local_addr().unwrap());
        let route = axum::routing::post({
            let started = started.clone();
            let release = release.clone();
            move |body: String| {
                let started = started.clone();
                let release = release.clone();
                async move {
                    let message: serde_json::Value = serde_json::from_str(&body).unwrap();
                    let result = match message["method"].as_str().unwrap_or("") {
                        "initialize" => {
                            serde_json::json!({"protocolVersion":mcp::PROTOCOLS[0],"capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}})
                        }
                        "tools/list" => {
                            serde_json::json!({"tools":[{"name":"wait","inputSchema":{"type":"object"}}]})
                        }
                        "tools/call" => {
                            started.notify_one();
                            release.notified().await;
                            serde_json::json!({"content":[{"type":"text","text":"complete response"}]})
                        }
                        _ => serde_json::json!({}),
                    };
                    (
                        [(header::CONTENT_TYPE, "application/json")],
                        serde_json::json!({"jsonrpc":"2.0","id":message["id"],"result":result})
                            .to_string(),
                    )
                }
            }
        });
        let server = tokio::spawn(async move {
            axum::serve(listener, axum::Router::new().route("/", route))
                .await
                .unwrap();
        });
        let proxy = PublisherProxy::new(Mounts::from([
            ("/".into(), Mount::Directory),
            (
                "/backend".into(),
                Mount::Http {
                    uri: upstream_uri.parse().unwrap(),
                    headers: HeaderMap::new(),
                },
            ),
        ]));
        let state = proxy.current.read().unwrap().clone();
        let init = forward(
            &state,
            publisher_rpc_request(
                "/",
                None,
                "initialize",
                serde_json::json!({"protocolVersion":mcp::PROTOCOLS[0]}),
            ),
        )
        .await;
        let session = init.headers()["Mcp-Session-Id"].to_str().unwrap();
        let body=serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"shell","arguments":{"command":"exec /backend/wait {}"}}}).to_string();
        let (mut peer, local) = duplex(4096);
        let mut connection = tokio::spawn(proxy.serve(local));
        peer.write_all(format!("POST / HTTP/1.1\r\nHost: {RELAY_HOST}\r\nMcp-Session-Id: {session}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        timeout(Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        peer.shutdown().await.unwrap();
        assert!(
            timeout(Duration::from_millis(25), &mut connection)
                .await
                .is_err(),
            "request half-close cancelled execution"
        );
        release.notify_one();
        let mut response = String::new();
        timeout(Duration::from_secs(2), peer.read_to_string(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert!(response.contains("complete response"), "{response}");
        timeout(Duration::from_secs(2), connection)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn publisher_rejects_truncated_request_headers() {
        let proxy = PublisherProxy::new(Mounts::new());
        let (mut peer, local) = duplex(4096);
        let connection = tokio::spawn(proxy.serve(local));
        peer.write_all(b"GET / HTTP/1.1\r\nHost:").await.unwrap();
        peer.shutdown().await.unwrap();
        let error = timeout(Duration::from_secs(2), connection)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(
            error
                .downcast_ref::<hyper::Error>()
                .is_some_and(hyper::Error::is_incomplete_message),
            "{error}"
        );
    }

    #[tokio::test]
    async fn public_file_endpoints_cannot_bypass_the_shell() {
        let scratch = crate::config::native::tests::Scratch::new();
        let file = scratch.0.join("tool");
        std::fs::write(&file, "private file").unwrap();
        let proxy = Proxy::new(Mounts::from([(
            "/tool".into(),
            Mount::Native(Arc::new(
                crate::config::native::NativeMount::open_auto(&file).unwrap(),
            ))
            .with_mode(0o400),
        )]));
        let request = Request::post("/tool")
            .header(header::HOST, RELAY_HOST)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({
                    "jsonrpc":"2.0", "id":1, "method":"tools/call",
                    "params":{"name":"ssmcp-program-that-must-not-run", "arguments":{}}
                })
                .to_string(),
            ))
            .unwrap();
        let response = forward(&proxy, request).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}
