mod stdio;

use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, Version, header},
    response::{IntoResponse, Response},
};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::net::TcpListener;

use crate::{
    Result,
    config::{Mount, Mounts},
};

struct Proxy {
    authority: String,
    origin: String,
    mounts: Mounts,
    stdio: stdio::Sessions,
    client: Client<HttpConnector, Body>,
}

pub(crate) async fn serve(
    listener: TcpListener,
    address: SocketAddr,
    mounts: Mounts,
) -> Result<()> {
    let authority = address.to_string();
    let mut connector = HttpConnector::new();
    connector.set_connect_timeout(Some(Duration::from_secs(5)));
    let state = Arc::new(Proxy {
        origin: format!("http://{authority}"),
        authority,
        mounts,
        stdio: stdio::Sessions::new(),
        client: Client::builder(TokioExecutor::new()).build(connector),
    });
    let router = Router::new().fallback(forward).with_state(state);
    axum::serve(listener, router).await?;
    Ok(())
}

fn strip_hop_headers(headers: &mut HeaderMap) {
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

async fn forward(State(proxy): State<Arc<Proxy>>, mut request: Request) -> Response {
    let mut hosts = request.headers().get_all(header::HOST).iter();
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    let origin = origins.next();
    if hosts
        .next()
        .is_none_or(|host| host != proxy.authority.as_str())
        || hosts.next().is_some()
        || origin.is_some_and(|origin| origin != proxy.origin.as_str())
        || origins.next().is_some()
    {
        return StatusCode::FORBIDDEN.into_response();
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
    let (upstream, upstream_headers) = match mount {
        Mount::Http { uri, headers } => (uri, headers),
        Mount::Stdio(config) => return proxy.stdio.forward(config, request).await,
    };
    let upstream_uri = match request.uri().query() {
        Some(query) => match with_query(upstream, query) {
            Ok(uri) => uri,
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        },
        None => upstream.clone(),
    };
    let rewrite_origin = origin.is_some();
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
