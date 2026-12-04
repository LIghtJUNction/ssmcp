mod cli;
mod local;
mod mcp;
mod meta;
mod skill;
mod stdio;

use axum::{
    body::Body,
    extract::Request,
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, Version, header},
    response::{IntoResponse, Response},
};
use hyper::{server::conn::http1, service::service_fn};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::{TokioExecutor, TokioIo, TokioTimer},
};
use std::{
    convert::Infallible,
    sync::{Arc, RwLock},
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
    published_prefix: RwLock<Option<String>>,
    meta: meta::Sessions,
    stdio: stdio::Sessions,
    cli_permits: Semaphore,
    client: Client<HttpConnector, Body>,
}

impl Proxy {
    pub(crate) fn new(mounts: Mounts) -> Arc<Self> {
        let mut connector = HttpConnector::new();
        connector.set_connect_timeout(Some(Duration::from_secs(5)));
        let proxy = Arc::new(Self {
            mounts,
            published_prefix: RwLock::new(None),
            meta: meta::Sessions::new(),
            stdio: stdio::Sessions::new(),
            cli_permits: Semaphore::new(cli::CONCURRENT_COMMANDS),
            client: Client::builder(TokioExecutor::new()).build(connector),
        });
        if proxy.mounts.values().any(Mount::is_meta) {
            meta::expire_sessions(Arc::downgrade(&proxy));
        }
        proxy
    }

    pub(crate) async fn serve(self: Arc<Self>, stream: DuplexStream) -> Result<()> {
        let service = service_fn(move |request| {
            let proxy = self.clone();
            async move { Ok::<_, Infallible>(forward(&proxy, request.map(Body::new)).await) }
        });
        http1::Builder::new()
            .timer(TokioTimer::new())
            .serve_connection(TokioIo::new(stream), service)
            .await?;
        Ok(())
    }

    pub(crate) fn empty_meta() -> Arc<Self> {
        Self::new(Mounts::from([("/".to_owned(), Mount::Meta)]))
    }

    pub(crate) fn set_publisher(&self, name: Option<&str>) {
        *self
            .published_prefix
            .write()
            .expect("publisher prefix lock") =
            name.map(|name| format!("{}/{name}", crate::tunnel::PUBLISHERS_DIR));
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
    upstream(proxy, mount, request).await
}

async fn upstream(proxy: &Proxy, mount: &Mount, mut request: Request) -> Response {
    let mount = match mount.resolve() {
        Ok(mount) => mount,
        Err(error) => {
            eprintln!("ssmcp: cannot load mount {}: {error}", request.uri().path());
            return StatusCode::BAD_GATEWAY.into_response();
        }
    };
    let (upstream, upstream_headers) = match mount {
        Mount::Http { uri, headers } => (uri, headers),
        Mount::Stdio(config) => return proxy.stdio.forward(config, request).await,
        Mount::Cli { program, cwd } => {
            return local::forward(
                local::Tool::Cli {
                    program,
                    cwd,
                    permits: &proxy.cli_permits,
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

    match proxy.client.request(request).await {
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
