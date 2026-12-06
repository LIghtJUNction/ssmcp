mod cli;
mod local;
pub(crate) mod mcp;
mod meta;
mod skill;
mod stdio;

pub(crate) use meta::{is_guide_path, split_direct_call};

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

pub(crate) struct Proxy {
    mounts: Mounts,
    published_prefix: Arc<RwLock<Option<String>>>,
    meta: Arc<meta::Sessions>,
    transports: Arc<Transports>,
}

struct Transports {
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

    pub(crate) fn has_meta_session(&self, owner: &str, headers: &HeaderMap) -> bool {
        self.meta.contains(owner, headers)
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
}

impl PublisherProxy {
    pub(crate) fn new(mounts: Mounts) -> Arc<Self> {
        let published_prefix = Arc::default();
        Arc::new(Self {
            current: RwLock::new(Proxy::new(mounts, Arc::clone(&published_prefix))),
            published_prefix,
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
        let previous = std::mem::replace(&mut *current, proxy);
        drop(current);
        drop(previous);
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
            .timer(TokioTimer::new())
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
    if request.method() == Method::OPTIONS && request.uri() == "/" {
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
        Mount::Imported(_) => unreachable!("an imported resource resolves to HTTP or stdio"),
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
