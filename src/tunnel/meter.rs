use ring::rand::{SecureRandom, SystemRandom};
use std::{
    io,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::{Body, Bytes},
    http::{HeaderValue, Request, StatusCode, Uri, header},
};
use futures_util::{StreamExt, stream};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use crate::Result;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MeterConfig {
    listen: SocketAddr,
    key_env: String,
    public_url: Option<String>,
    #[serde(default)]
    owner_terminal_enabled: bool,
    #[serde(default)]
    tool_call_statistics: bool,
    #[serde(default)]
    system_resources_v1: bool,
    #[serde(default)]
    filesystem_layout_read_v1: bool,
    #[serde(default)]
    filesystem_layout_file_read_v1: bool,
    #[serde(default)]
    personal_route_registry_v1: bool,
}

#[derive(Clone)]
pub(super) struct Meter {
    client: Client<HttpConnector, Body>,
    endpoint: Uri,
    key: HeaderValue,
    public_url: Option<String>,
    owner_terminal_enabled: bool,
    tool_call_statistics: bool,
    tool_call_protocol: Arc<AtomicBool>,
    system_resources_v1: bool,
    filesystem_layout_read_v1: bool,
    filesystem_layout_file_read_v1: bool,
    personal_route_registry_v1: bool,
}

#[derive(Serialize)]
struct Usage<'a> {
    uploaded: bool,
    bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<&'a str>,
}

impl Meter {
    pub(super) fn new(config: MeterConfig) -> Result<Self> {
        if !config.listen.ip().is_loopback() || config.listen.port() == 0 {
            return Err("meter.listen must be a loopback address with a nonzero port".into());
        }
        Ok(Self {
            client: Client::builder(TokioExecutor::new())
                // A Meter restart can invalidate an idle pooled socket.
                // Hyper retries only a queued request that was never sent.
                .retry_canceled_requests(true)
                .build_http(),
            endpoint: format!("http://{}/internal/reserve", config.listen).parse()?,
            key: super::token(&config.key_env)?.parse()?,
            public_url: config.public_url,
            owner_terminal_enabled: config.owner_terminal_enabled,
            tool_call_statistics: config.tool_call_statistics,
            tool_call_protocol: Arc::new(AtomicBool::new(false)),
            system_resources_v1: config.system_resources_v1,
            filesystem_layout_read_v1: config.filesystem_layout_read_v1,
            filesystem_layout_file_read_v1: config.filesystem_layout_file_read_v1,
            personal_route_registry_v1: config.personal_route_registry_v1,
        })
    }

    pub(super) fn public_url(&self) -> Option<&str> {
        self.public_url.as_deref()
    }

    pub(super) fn owner_terminal_enabled(&self) -> bool {
        self.owner_terminal_enabled
    }

    /// Notify the configured local Meter of one accepted external RPC. One
    /// receiver-generated event survives an uncertain transport retry; never
    /// use the caller's JSON-RPC ID as an idempotency key.
    pub(super) async fn record_tool_call(
        &self,
        bearer: &HeaderValue,
    ) -> std::result::Result<(), StatusCode> {
        if !self.tool_call_statistics {
            return Ok(());
        }
        if !self.tool_call_protocol.load(Ordering::Acquire) {
            self.negotiate_tool_calls(bearer).await?;
        }
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            .as_secs();
        let mut nonce = [0u8; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let event = format!("{timestamp:020}:{}", data_encoding::HEXLOWER.encode(&nonce));
        self.record_tool_event(bearer, &event).await
    }

    async fn negotiate_tool_calls(
        &self,
        bearer: &HeaderValue,
    ) -> std::result::Result<(), StatusCode> {
        let mut uri = self.endpoint.clone().into_parts();
        uri.path_and_query = Some(
            "/internal/tool-calls/capability"
                .parse()
                .expect("static statistics capability route"),
        );
        let uri = Uri::from_parts(uri).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let request = Request::get(uri)
            .header(header::AUTHORIZATION, bearer)
            .header("x-meter-key", &self.key)
            .body(Body::empty())
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        match timeout(Duration::from_secs(3), self.client.request(request)).await {
            Ok(Ok(reply)) if reply.status() == StatusCode::NO_CONTENT => {
                let mut versions = reply.headers().get_all("x-ssmcp-tool-calls").iter();
                if versions.next().is_some_and(|v| v == "v1") && versions.next().is_none() {
                    self.tool_call_protocol.store(true, Ordering::Release);
                    Ok(())
                } else {
                    Err(StatusCode::SERVICE_UNAVAILABLE)
                }
            }
            Ok(Ok(reply))
                if matches!(
                    reply.status(),
                    StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                ) =>
            {
                Err(reply.status())
            }
            _ => Err(StatusCode::SERVICE_UNAVAILABLE),
        }
    }

    async fn record_tool_event(
        &self,
        bearer: &HeaderValue,
        event: &str,
    ) -> std::result::Result<(), StatusCode> {
        let mut uri = self.endpoint.clone().into_parts();
        uri.path_and_query = Some(
            "/internal/tool-calls"
                .parse()
                .expect("static admissions route"),
        );
        let uri = Uri::from_parts(uri).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let bytes = serde_json::to_vec(&serde_json::json!({"event":event}))
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        for attempt in 0..2 {
            let request = Request::post(uri.clone())
                .header(header::AUTHORIZATION, bearer)
                .header("x-meter-key", &self.key)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(bytes.clone()))
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            match timeout(Duration::from_secs(3), self.client.request(request)).await {
                Ok(Ok(reply)) if reply.status() == StatusCode::NO_CONTENT => return Ok(()),
                Ok(Ok(reply))
                    if matches!(
                        reply.status(),
                        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                    ) =>
                {
                    return Err(reply.status());
                }
                Ok(Ok(_)) => return Err(StatusCode::SERVICE_UNAVAILABLE),
                _ if attempt == 0 => continue,
                _ => return Err(StatusCode::SERVICE_UNAVAILABLE),
            }
        }
        Err(StatusCode::SERVICE_UNAVAILABLE)
    }

    pub(super) fn system_resources_v1(&self) -> bool {
        self.system_resources_v1
    }

    pub(super) fn filesystem_layout_read_v1(&self) -> bool {
        self.filesystem_layout_read_v1
    }

    pub(super) fn filesystem_layout_file_read_v1(&self) -> bool {
        self.filesystem_layout_file_read_v1
    }

    #[allow(dead_code)]
    pub(super) fn personal_route_registry_v1(&self) -> bool {
        self.personal_route_registry_v1
    }

    /// Separate bounded internal call. No automatic replay of a proof or
    /// potentially committed route identity after transport uncertainty.
    #[allow(dead_code)]
    pub(super) async fn personal_route(
        &self,
        bearer: &HeaderValue,
        envelope: &serde_json::Value,
    ) -> std::result::Result<serde_json::Value, StatusCode> {
        if !self.personal_route_registry_v1 {
            return Err(StatusCode::NOT_FOUND);
        }
        let bytes = serde_json::to_vec(envelope).map_err(|_| StatusCode::BAD_REQUEST)?;
        if bytes.len() > 64 * 1024 {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        let mut uri = self.endpoint.clone().into_parts();
        uri.path_and_query = Some("/internal/personal-route".parse().expect("fixed route"));
        let uri = Uri::from_parts(uri).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let request = Request::post(uri)
            .header(header::AUTHORIZATION, bearer)
            .header("x-meter-key", &self.key)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(bytes))
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        timeout(Duration::from_secs(5), async {
            let response = self
                .client
                .request(request)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            if !response.status().is_success() {
                return Err(response.status());
            }
            let body = axum::body::to_bytes(Body::new(response.into_body()), 16 * 1024)
                .await
                .map_err(|_| StatusCode::BAD_GATEWAY)?;
            serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_GATEWAY)
        })
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    }

    pub(super) async fn terminal_publication(
        &self,
        bearer: &HeaderValue,
        resource: &str,
    ) -> std::result::Result<(), StatusCode> {
        self.terminal_gate(
            "/internal/owner-terminal/publication",
            bearer,
            serde_json::json!({"publish_resource":resource}),
        )
        .await
    }

    pub(super) async fn terminal_pair(
        &self,
        consumer: &HeaderValue,
        publisher: &HeaderValue,
        resource: &str,
    ) -> std::result::Result<(), StatusCode> {
        let publisher = publisher
            .to_str()
            .ok()
            .and_then(|value| value.strip_prefix("Bearer "))
            .ok_or(StatusCode::FORBIDDEN)?;
        self.terminal_gate(
            "/internal/owner-terminal/consent",
            consumer,
            serde_json::json!({"publisher_bearer":publisher,"publish_resource":resource}),
        )
        .await
    }

    async fn terminal_gate(
        &self,
        route: &'static str,
        bearer: &HeaderValue,
        data: serde_json::Value,
    ) -> std::result::Result<(), StatusCode> {
        if !self.owner_terminal_enabled {
            return Err(StatusCode::NOT_FOUND);
        }
        let mut uri = self.endpoint.clone().into_parts();
        uri.path_and_query = Some(route.parse().expect("static terminal consent route"));
        let uri = Uri::from_parts(uri).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let request = Request::post(uri)
            .header(header::AUTHORIZATION, bearer)
            .header("x-meter-key", &self.key)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(data.to_string()))
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        match timeout(Duration::from_secs(3), self.client.request(request)).await {
            Ok(Ok(response)) if response.status() == StatusCode::NO_CONTENT => Ok(()),
            Ok(Ok(response))
                if matches!(
                    response.status(),
                    StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                ) =>
            {
                Err(StatusCode::FORBIDDEN)
            }
            _ => Err(StatusCode::SERVICE_UNAVAILABLE),
        }
    }

    pub(super) async fn access(
        &self,
        bearer: &HeaderValue,
        query: &serde_json::Value,
    ) -> std::result::Result<serde_json::Value, StatusCode> {
        self.query("/internal/access", Some(bearer), query).await
    }

    pub(super) async fn shares(
        &self,
        query: &serde_json::Value,
    ) -> std::result::Result<serde_json::Value, StatusCode> {
        let result = self.query("/internal/shares", None, query).await;
        // A policy lookup or verified block read may race a Meter restart.
        // Never replay a signed operation, capture ticket or usage reservation.
        if matches!(result, Err(StatusCode::SERVICE_UNAVAILABLE))
            && matches!(query["op"].as_str(), Some("check" | "snapshot" | "index"))
            && query.get("bytes").is_none()
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
            return self.query("/internal/shares", None, query).await;
        }
        result
    }

    async fn query(
        &self,
        route: &'static str,
        bearer: Option<&HeaderValue>,
        query: &serde_json::Value,
    ) -> std::result::Result<serde_json::Value, StatusCode> {
        let mut uri = self.endpoint.clone().into_parts();
        uri.path_and_query = Some(route.parse().expect("static policy route"));
        let uri = Uri::from_parts(uri).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let mut request = Request::post(uri);
        if let Some(bearer) = bearer {
            request = request.header(header::AUTHORIZATION, bearer);
        }
        let request = request
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-meter-key", &self.key)
            .body(Body::from(query.to_string()))
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let wait = if matches!(
            query["op"].as_str(),
            Some("federate" | "action" | "snapshot")
        ) {
            20
        } else {
            5
        };
        timeout(Duration::from_secs(wait), async {
            let response = self
                .client
                .request(request)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            if !response.status().is_success() {
                return Err(response.status());
            }
            let body = axum::body::to_bytes(Body::new(response.into_body()), 8 * 1024 * 1024)
                .await
                .map_err(|_| StatusCode::BAD_GATEWAY)?;
            serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_GATEWAY)
        })
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    }

    pub(super) async fn reserve(
        &self,
        bearer: &HeaderValue,
        uploaded: bool,
        bytes: usize,
    ) -> std::result::Result<(), StatusCode> {
        self.submit(
            bearer,
            Usage {
                uploaded,
                bytes,
                username: None,
            },
        )
        .await
        .map(|_| ())
    }

    pub(super) async fn authorize_name(
        &self,
        bearer: &HeaderValue,
        username: &str,
    ) -> std::result::Result<(), StatusCode> {
        self.submit(
            bearer,
            Usage {
                uploaded: true,
                bytes: 0,
                username: Some(username),
            },
        )
        .await
        .map(|_| ())
    }

    pub(super) async fn authenticate(
        &self,
        bearer: &HeaderValue,
    ) -> std::result::Result<Option<String>, StatusCode> {
        self.submit(
            bearer,
            Usage {
                uploaded: true,
                bytes: 0,
                username: None,
            },
        )
        .await
    }

    async fn submit(
        &self,
        bearer: &HeaderValue,
        usage: Usage<'_>,
    ) -> std::result::Result<Option<String>, StatusCode> {
        let json = serde_json::to_vec(&usage).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let request = Request::post(self.endpoint.clone())
            .header(header::AUTHORIZATION, bearer)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-meter-key", &self.key)
            .body(Body::from(json))
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let Ok(Ok(reply)) = timeout(Duration::from_secs(3), self.client.request(request)).await
        else {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        };
        match reply.status() {
            StatusCode::NO_CONTENT => {
                let mut values = reply.headers().get_all("x-ssmcp-workload-client").iter();
                let client = values
                    .next()
                    .map(|value| {
                        value
                            .to_str()
                            .ok()
                            .filter(|value| {
                                value.len() == 64
                                    && value
                                        .bytes()
                                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                            })
                            .map(str::to_owned)
                            .ok_or(StatusCode::SERVICE_UNAVAILABLE)
                    })
                    .transpose()?;
                if values.next().is_some() {
                    return Err(StatusCode::SERVICE_UNAVAILABLE);
                }
                Ok(client)
            }
            StatusCode::PAYMENT_REQUIRED => Err(StatusCode::PAYMENT_REQUIRED),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(StatusCode::FORBIDDEN),
            _ => Err(StatusCode::SERVICE_UNAVAILABLE),
        }
    }

    pub(super) async fn body(
        &self,
        body: Body,
        bearer: HeaderValue,
        uploaded: bool,
    ) -> std::result::Result<Body, StatusCode> {
        let mut data = body.into_data_stream();
        let first = match data.next().await {
            Some(Ok(bytes)) => bytes,
            Some(Err(_)) => return Err(StatusCode::BAD_GATEWAY),
            None => return Ok(Body::empty()),
        };
        self.reserve(&bearer, uploaded, first.len()).await?;
        let meter = self.clone();
        let tail = stream::unfold(Some(data), move |state| {
            let meter = meter.clone();
            let bearer = bearer.clone();
            async move {
                let mut data = state?;
                let chunk = match data.next().await? {
                    Ok(chunk) => chunk,
                    Err(error) => return Some((Err(io::Error::other(error)), None)),
                };
                match meter.reserve(&bearer, uploaded, chunk.len()).await {
                    Ok(()) => Some((Ok(chunk), Some(data))),
                    Err(status) => Some((Err(io::Error::other(status.to_string())), None)),
                }
            }
        });
        Ok(Body::from_stream(
            stream::once(async move { Ok::<Bytes, io::Error>(first) }).chain(tail),
        ))
    }
}
