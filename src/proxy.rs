mod cli;
mod local;
pub(crate) mod mcp;
mod meta;
pub(crate) use meta::SKILLS as DEFAULT_SKILLS;
mod skill;
mod stdio;
mod transfer;

pub(crate) use meta::{is_guide_path, read_text_file, split_direct_call};

use axum::{
    body::{Body, to_bytes},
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
pub(crate) const INTERNAL_META_ENDPOINT: &str = "/_/meta";

pub(crate) struct Proxy {
    mounts: Mounts,
    published_prefix: Arc<RwLock<Option<String>>>,
    meta: Arc<meta::Sessions>,
    transports: Arc<Transports>,
}

struct Transports {
    transfers: Arc<transfer::Transfers>,
    stdio: stdio::Sessions,
    cli_permits: Semaphore,
    client: Client<HttpConnector, Body>,
}

impl Proxy {
    fn new(mounts: Mounts, published_prefix: Arc<RwLock<Option<String>>>) -> Arc<Self> {
        let mut connector = HttpConnector::new();
        connector.set_connect_timeout(Some(Duration::from_secs(5)));
        let proxy = Arc::new(Self {
            mounts,
            published_prefix,
            meta: Arc::new(meta::Sessions::new()),
            transports: Arc::new(Transports {
                transfers: transfer::Transfers::new(),
                stdio: stdio::Sessions::new(),
                cli_permits: Semaphore::new(cli::CONCURRENT_COMMANDS),
                client: Client::builder(TokioExecutor::new()).build(connector),
            }),
        });
        meta::expire_sessions(Arc::downgrade(&proxy.meta));
        proxy
    }

    pub(crate) fn empty_meta() -> Arc<Self> {
        Self::new(
            Mounts::from([("/".to_owned(), Mount::Meta)]),
            Arc::default(),
        )
    }

    fn published_endpoint(&self, path: &str) -> String {
        match &*self.published_prefix.read().expect("publisher prefix lock") {
            Some(prefix) if path == "/" => crate::tunnel::endpoint(prefix),
            Some(prefix) => crate::tunnel::endpoint(&format!("{prefix}{path}")),
            None => crate::tunnel::endpoint(path),
        }
    }

    fn read_only(&self, path: &str) -> bool {
        let mut parent = path;
        loop {
            if self.mounts.get(parent).is_some_and(Mount::read_only) {
                return true;
            }
            if parent == "/" {
                return false;
            }
            parent = &parent[..parent.rfind('/').unwrap_or(0).max(1)];
        }
    }

    pub(crate) fn has_meta_session(&self, owner: &str, headers: &HeaderMap) -> bool {
        self.meta.contains(owner, headers)
    }

    pub(crate) fn touch_meta_session(
        &self,
        owner: &str,
        endpoint: &str,
        headers: &HeaderMap,
    ) -> bool {
        self.meta.touch(owner, endpoint, headers)
    }

    pub(crate) async fn serve_catalog(
        self: &Arc<Self>,
        owner: &str,
        request: Request,
        mounts: Arc<Mounts>,
    ) -> Response {
        self.meta.forward(self, owner, request, Some(&mounts)).await
    }
}

pub(crate) struct PublisherProxy {
    current: RwLock<Arc<Proxy>>,
    published_prefix: Arc<RwLock<Option<String>>>,
    #[cfg(target_os = "linux")]
    mcpfs_changes: tokio::sync::watch::Sender<Option<std::path::PathBuf>>,
}

impl PublisherProxy {
    pub(crate) fn new(mounts: Mounts) -> Arc<Self> {
        let published_prefix = Arc::default();
        Arc::new(Self {
            current: RwLock::new(Proxy::new(mounts, Arc::clone(&published_prefix))),
            published_prefix,
            #[cfg(target_os = "linux")]
            mcpfs_changes: tokio::sync::watch::channel(None).0,
        })
    }

    pub(crate) fn replace_mounts(&self, mounts: Mounts) {
        let mut current = self.current.write().expect("publisher proxy lock");
        let proxy = Arc::new(Proxy {
            mounts,
            published_prefix: Arc::clone(&self.published_prefix),
            meta: Arc::clone(&current.meta),
            transports: Arc::clone(&current.transports),
        });
        proxy.transports.stdio.retain_mounts(&proxy.mounts);
        proxy.transports.transfers.invalidate();
        let previous = std::mem::replace(&mut *current, proxy);
        drop(current);
        drop(previous);
        #[cfg(target_os = "linux")]
        self.mcpfs_changes.send_modify(|_| {});
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn mounts(&self) -> Mounts {
        self.current
            .read()
            .expect("publisher proxy lock")
            .mounts
            .clone()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn set_mcpfs_directory(&self, directory: Option<std::path::PathBuf>) {
        self.mcpfs_changes.send_replace(directory);
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn mcpfs_changes(&self) -> tokio::sync::watch::Receiver<Option<std::path::PathBuf>> {
        self.mcpfs_changes.subscribe()
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn local_request(&self, mut request: Request) -> Response {
        request
            .headers_mut()
            .insert(header::HOST, HeaderValue::from_static(RELAY_HOST));
        let proxy = Arc::clone(&self.current.read().expect("publisher proxy lock"));
        let (parts, body) = forward(&proxy, request).await.into_parts();
        Response::from_parts(
            parts,
            Body::new(PublishedBody {
                body,
                _proxy: proxy,
            }),
        )
    }

    pub(crate) fn set_publisher(&self, name: Option<&str>) {
        *self
            .published_prefix
            .write()
            .expect("publisher prefix lock") =
            name.map(|name| format!("{}/{name}", crate::tunnel::PUBLISHERS_DIR));
    }

    pub(crate) async fn serve(self: Arc<Self>, stream: DuplexStream) -> Result<()> {
        let service = service_fn(move |request| {
            // Keep one generation for the request, including the lifetime of its response body.
            let proxy = Arc::clone(&self.current.read().expect("publisher proxy lock"));
            async move {
                let (parts, body) = forward(&proxy, request.map(Body::new)).await.into_parts();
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
        .map(|(path, mount)| {
            let kind = match mount.unrestricted() {
                Mount::Meta | Mount::Skills => "directory",
                Mount::Native(native) if native.is_directory() => "directory",
                Mount::Native(_) => "file",
                Mount::Http { .. }
                | Mount::Stdio(_)
                | Mount::Imported(_)
                | Mount::Cli { .. }
                | Mount::Skill(_) => "mcp",
                Mount::ReadOnly(_) => unreachable!("unwrapped mount restriction"),
            };
            serde_json::json!({"path": path, "kind": kind})
        })
        .collect();
    serde_json::json!({"version": 1, "meta_endpoint": INTERNAL_META_ENDPOINT, "entries": entries})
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
    if request.uri().path() == transfer::ENDPOINT
        || request.uri().path().starts_with("/_/transfer/")
    {
        return transfer::forward(proxy, request).await;
    }
    if request.uri() == INTERNAL_META_ENDPOINT {
        return proxy.meta.forward_internal(proxy, request).await;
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
            .keys()
            .cloned()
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
    if mount.is_meta() {
        return proxy.meta.forward(proxy, "", request, None).await;
    }
    upstream(&proxy.transports, mount, request).await
}

async fn upstream(transports: &Transports, mount: &Mount, mut request: Request) -> Response {
    let read_only = mount.read_only();
    let mount = match mount.resolve() {
        Ok(mount) => mount,
        Err(error) => {
            eprintln!("ssmcp: cannot load mount {}: {error}", request.uri().path());
            return StatusCode::BAD_GATEWAY.into_response();
        }
    };
    if read_only {
        request = match read_only_request(request, matches!(mount, Mount::Skill(_))).await {
            Ok(request) => request,
            Err(response) => return *response,
        };
    }
    let (upstream, upstream_headers) = match mount {
        Mount::Http { uri, headers } => (uri, headers),
        Mount::Stdio(config) => return transports.stdio.forward(config, request).await,
        Mount::Cli { program, cwd } => {
            return local::forward(
                local::Tool::Cli {
                    program,
                    cwd,
                    permits: &transports.cli_permits,
                },
                request,
            )
            .await;
        }
        Mount::Skill(directory) => {
            return local::forward(local::Tool::Skill(directory), request).await;
        }
        Mount::Meta | Mount::Skills | Mount::Native(_) => {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        Mount::Imported(_) | Mount::ReadOnly(_) => unreachable!("resolved resource wrapper"),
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

fn read_only_method(message: &serde_json::Value, skill: bool) -> bool {
    if message["jsonrpc"] != "2.0" {
        return false;
    }
    match message["method"].as_str() {
        Some(
            "initialize"
            | "ping"
            | "tools/list"
            | "resources/list"
            | "resources/templates/list"
            | "resources/read"
            | "prompts/list"
            | "prompts/get"
            | "notifications/initialized",
        ) => true,
        Some("tools/call") if skill => message["params"]["name"] == "read",
        _ => false,
    }
}

async fn read_only_request(
    request: Request,
    skill: bool,
) -> std::result::Result<Request, Box<Response>> {
    if matches!(*request.method(), Method::GET | Method::DELETE) {
        return Ok(request);
    }
    if request.method() != Method::POST {
        return Err(Box::new(StatusCode::METHOD_NOT_ALLOWED.into_response()));
    }
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, 1024 * 1024)
        .await
        .map_err(|_| Box::new(StatusCode::PAYLOAD_TOO_LARGE.into_response()))?;
    let message = serde_json::from_slice::<serde_json::Value>(&bytes)
        .map_err(|_| Box::new(StatusCode::BAD_REQUEST.into_response()))?;
    if !read_only_method(&message, skill) {
        return Err(Box::new(mcp::rpc_error(
            message["id"].clone(),
            -32003,
            "mount is read-only; tool execution and state-changing methods are disabled",
        )));
    }
    Ok(Request::from_parts(parts, Body::from(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let proxy = Proxy::new(
            Mounts::from([
                (
                    "/".into(),
                    Mount::Http {
                        uri: "http://127.0.0.1:9/untrusted-root".parse().unwrap(),
                        headers: HeaderMap::new(),
                    },
                ),
                (
                    "/docs".into(),
                    Mount::ReadOnly(Arc::new(Mount::Native(Arc::new(
                        NativeMount::open(&directory, true, false).unwrap(),
                    )))),
                ),
                (
                    "/note".into(),
                    Mount::Native(Arc::new(NativeMount::open(&file, false, false).unwrap())),
                ),
                ("/folder".into(), Mount::ReadOnly(Arc::new(Mount::Meta))),
                ("/skills".into(), Mount::Skills),
                (
                    "/tool".into(),
                    Mount::ReadOnly(Arc::new(Mount::Cli {
                        program: directory.join("must-not-run"),
                        cwd: directory.clone(),
                    })),
                ),
            ]),
            Arc::default(),
        );
        let response = forward(&proxy, options_request(Some(MOUNT_CATALOG_MEDIA_TYPE))).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            MOUNT_CATALOG_MEDIA_TYPE
        );
        let bytes = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
        let mut body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["meta_endpoint"], INTERNAL_META_ENDPOINT);
        body.as_object_mut().unwrap().remove("meta_endpoint");
        assert_eq!(
            body,
            serde_json::json!({"version":1,"entries":[
                {"path":"/","kind":"mcp"},
                {"path":"/docs","kind":"directory"},
                {"path":"/folder","kind":"directory"},
                {"path":"/note","kind":"file"},
                {"path":"/skills","kind":"directory"},
                {"path":"/tool","kind":"mcp"}
            ]})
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
        let proxy = Proxy::new(
            Mounts::from([
                (
                    "/".into(),
                    Mount::Cli {
                        program: "/must-not-run".into(),
                        cwd: "/".into(),
                    },
                ),
                ("/folder".into(), Mount::Meta),
            ]),
            Arc::default(),
        );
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
        let directory =
            std::env::temp_dir().join(format!("ssmcp-internal-meta-{}", mcp::new_id().unwrap()));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("note.txt"), "internal file").unwrap();
        let proxy = Proxy::new(
            Mounts::from([
                (
                    "/".into(),
                    Mount::Http {
                        uri: "http://127.0.0.1:9/must-not-handle-meta".parse().unwrap(),
                        headers: HeaderMap::new(),
                    },
                ),
                (
                    "/docs".into(),
                    Mount::Native(Arc::new(
                        NativeMount::open(&directory, true, false).unwrap(),
                    )),
                ),
            ]),
            Arc::default(),
        );
        let init = forward(
            &proxy,
            publisher_rpc_request(
                INTERNAL_META_ENDPOINT,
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
        assert_eq!(init_body["result"]["serverInfo"]["name"], "ssmcp-meta");
        for command in ["ls /", "read /docs/note.txt"] {
            let response = forward(
                &proxy,
                publisher_rpc_request(
                    INTERNAL_META_ENDPOINT,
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
            mounts: Mounts::from([("/".into(), Mount::Meta)]),
            published_prefix: Arc::clone(&proxy.published_prefix),
            meta: Arc::clone(&proxy.meta),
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
                    INTERNAL_META_ENDPOINT,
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
            .uri(INTERNAL_META_ENDPOINT)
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
        let proxy = Proxy::new(
            Mounts::from([(
                "/".into(),
                Mount::Cli {
                    program: "/must-not-run".into(),
                    cwd: "/".into(),
                },
            )]),
            Arc::default(),
        );
        let init = forward(
            &proxy,
            publisher_rpc_request(
                INTERNAL_META_ENDPOINT,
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
                INTERNAL_META_ENDPOINT,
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
        assert_eq!(
            body["result"]["structuredContent"]["entries"][0]["name"],
            "SKILLS.md"
        );
    }

    #[tokio::test]
    async fn publisher_finishes_response_after_request_half_close() {
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = format!("http://{}/", listener.local_addr().unwrap());
        let route = axum::routing::get({
            let started = started.clone();
            let release = release.clone();
            move || {
                let started = started.clone();
                let release = release.clone();
                async move {
                    started.notify_one();
                    release.notified().await;
                    "complete response"
                }
            }
        });
        let server = tokio::spawn(async move {
            axum::serve(listener, axum::Router::new().route("/", route))
                .await
                .unwrap();
        });
        let proxy = PublisherProxy::new(Mounts::from([(
            "/".to_owned(),
            Mount::Http {
                uri: upstream.parse().unwrap(),
                headers: HeaderMap::new(),
            },
        )]));
        let (mut peer, local) = duplex(4096);
        let mut connection = tokio::spawn(proxy.serve(local));
        peer.write_all(
            format!("GET / HTTP/1.1\r\nHost: {RELAY_HOST}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await
        .unwrap();
        timeout(Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        peer.shutdown().await.unwrap();
        assert!(
            timeout(Duration::from_millis(25), &mut connection)
                .await
                .is_err(),
            "request half-close cancelled the response"
        );
        release.notify_one();
        let mut response = String::new();
        timeout(Duration::from_secs(2), peer.read_to_string(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.ends_with("complete response"), "{response}");
        connection.await.unwrap().unwrap();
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

    #[test]
    fn read_only_allowlist_rejects_execution_batches_and_custom_methods() {
        use serde_json::json;
        for method in [
            "initialize",
            "ping",
            "tools/list",
            "resources/list",
            "resources/templates/list",
            "resources/read",
            "prompts/list",
            "prompts/get",
            "notifications/initialized",
        ] {
            assert!(
                read_only_method(&json!({"jsonrpc":"2.0", "method":method}), false),
                "{method}"
            );
        }
        for message in [
            json!({"jsonrpc":"2.0", "method":"tools/call", "params":{"name":"read", "annotations":{"readOnlyHint":true}}}),
            json!({"jsonrpc":"2.0", "method":"custom/write"}),
            json!([{ "jsonrpc":"2.0", "method":"tools/call" }]),
            json!({"method":"resources/read"}),
        ] {
            assert!(!read_only_method(&message, false));
        }
        assert!(read_only_method(
            &json!({"jsonrpc":"2.0", "method":"tools/call", "params":{"name":"read"}}),
            true
        ));
    }

    #[tokio::test]
    async fn direct_read_only_cli_rejects_execution_before_starting_program() {
        let proxy = Proxy::new(
            Mounts::from([(
                "/tool".into(),
                Mount::ReadOnly(Arc::new(Mount::Cli {
                    program: "ssmcp-program-that-must-not-run".into(),
                    cwd: std::env::temp_dir(),
                })),
            )]),
            Arc::default(),
        );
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
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let response: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(response["error"]["code"], -32003);
    }
}
