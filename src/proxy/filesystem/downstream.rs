//! An MCP client for an already mounted HTTP or stdio resource.

use std::{sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderValue, Method, StatusCode, header},
    response::Response,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::{task::JoinHandle, time::timeout};

use super::super::{
    Proxy, Transports,
    mcp::{PROTOCOL_HEADER, PROTOCOLS, SESSION_HEADER},
    upstream,
};
use crate::{Result, config::Mount};

const NETWORK_TIMEOUT: Duration = Duration::from_secs(30);
const TOOL_TIMEOUT: Duration = Duration::from_mins(2);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);
const RESPONSE_LIMIT: usize = 8 * 1024 * 1024;
const TOOL_LIST_LIMIT: usize = 1024 * 1024;
const TOOL_PAGES: usize = 16;

pub(super) struct Downstream {
    pub(super) path: String,
    transports: Arc<Transports>,
    mount: Mount,
    session: Option<HeaderValue>,
    version: Option<HeaderValue>,
    next_id: u64,
    has_tools: bool,
    has_resources: bool,
    stdio_events: Option<JoinHandle<()>>,
}

impl Downstream {
    pub(super) async fn connect(proxy: &Arc<Proxy>, path: String) -> Result<Self> {
        let mut target = Self {
            transports: Arc::clone(&proxy.transports),
            mount: proxy.mounts.get(&path).ok_or("mount not found")?.clone(),
            path,
            session: None,
            version: None,
            next_id: 1,
            has_tools: false,
            has_resources: false,
            stdio_events: None,
        };
        timeout(NETWORK_TIMEOUT, target.initialize())
            .await
            .map_err(|_| "MCP initialize timed out")??;
        if matches!(target.mount.resolve()?, Mount::Stdio(_)) {
            let request = target.request(Method::GET, None)?;
            let transports = Arc::clone(&target.transports);
            let mount = target.mount.clone();
            // Stdio uses a bounded HTTP event queue. Drain it while a shell owns the session.
            target.stdio_events = Some(tokio::spawn(async move {
                let response = upstream(&transports, &mount, request).await;
                let mut body = response.into_body().into_data_stream();
                while let Some(Ok(_)) = body.next().await {}
            }));
        }
        Ok(target)
    }

    async fn initialize(&mut self) -> Result<()> {
        let (id, request) = self.rpc(
            "initialize",
            json!({
                "protocolVersion": PROTOCOLS[0],
                "capabilities": {},
                "clientInfo": {"name": "ssmcp-filesystem", "version": env!("CARGO_PKG_VERSION")}
            }),
        )?;
        let response = upstream(&self.transports, &self.mount, request).await;
        self.session = response.headers().get(SESSION_HEADER).cloned();
        let result = response_result(response, id).await?;
        let version = result["protocolVersion"]
            .as_str()
            .filter(|version| PROTOCOLS.contains(version))
            .ok_or("upstream did not negotiate a supported MCP protocol version")?;
        self.version = Some(HeaderValue::from_str(version)?);
        self.has_tools = result["capabilities"].get("tools").is_some();
        self.has_resources = result["capabilities"].get("resources").is_some();
        let request = self.request(
            Method::POST,
            Some(json!({
                "jsonrpc": "2.0", "method": "notifications/initialized"
            })),
        )?;
        let response = upstream(&self.transports, &self.mount, request).await;
        if !response.status().is_success() {
            return Err(format!(
                "upstream initialization failed with HTTP {}",
                response.status()
            )
            .into());
        }
        Ok(())
    }

    pub(super) async fn tools(&mut self) -> Result<Value> {
        if !self.has_tools {
            return Ok(json!([]));
        }
        let mut tools = Vec::new();
        let mut cursor = None;
        let mut bytes = 0;
        for _ in 0..TOOL_PAGES {
            let params = cursor.map_or_else(|| json!({}), |cursor| json!({"cursor": cursor}));
            let result = self.send("tools/list", params, NETWORK_TIMEOUT).await?;
            let page = result["tools"]
                .as_array()
                .ok_or("invalid upstream tool list")?;
            bytes += serde_json::to_vec(page)?.len();
            if bytes > TOOL_LIST_LIMIT {
                return Err("upstream tool list exceeds 1 MiB".into());
            }
            tools.extend(page.iter().cloned());
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if cursor.is_none() {
                return Ok(Value::Array(tools));
            }
        }
        Err("upstream tool list has too many pages".into())
    }

    pub(super) async fn resources(&mut self) -> Result<Vec<Value>> {
        if !self.has_resources {
            return Ok(Vec::new());
        }
        let mut resources = Vec::new();
        let mut cursor = None;
        let mut bytes = 0;
        for _ in 0..TOOL_PAGES {
            let params = cursor.map_or_else(|| json!({}), |cursor| json!({"cursor": cursor}));
            let result = self.send("resources/list", params, NETWORK_TIMEOUT).await?;
            let page = result["resources"]
                .as_array()
                .ok_or("invalid upstream resource list")?;
            bytes += serde_json::to_vec(page)?.len();
            if bytes > TOOL_LIST_LIMIT {
                return Err("upstream resource list exceeds 1 MiB".into());
            }
            resources.extend(page.iter().cloned());
            cursor = result["nextCursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                return Ok(resources);
            }
        }
        Err("upstream resource list has too many pages".into())
    }

    pub(super) async fn read_resource(&mut self, uri: &str) -> Result<Vec<u8>> {
        let result = self
            .send("resources/read", json!({"uri":uri}), NETWORK_TIMEOUT)
            .await?;
        let contents = result["contents"]
            .as_array()
            .ok_or("invalid resource contents")?;
        if let [value] = contents.as_slice() {
            if let Some(text) = value["text"].as_str() {
                return Ok(text.as_bytes().to_vec());
            }
            if let Some(blob) = value["blob"].as_str() {
                return data_encoding::BASE64
                    .decode(blob.as_bytes())
                    .map_err(Into::into);
            }
        }
        serde_json::to_vec_pretty(&result).map_err(Into::into)
    }

    pub(super) async fn call(&mut self, tool: &str, arguments: Value) -> Result<Value> {
        self.send(
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
            TOOL_TIMEOUT,
        )
        .await
    }

    async fn send(&mut self, method: &str, params: Value, limit: Duration) -> Result<Value> {
        let (id, request) = self.rpc(method, params)?;
        timeout(limit, async {
            let response = upstream(&self.transports, &self.mount, request).await;
            response_result(response, id).await
        })
        .await
        .map_err(|_| "MCP request timed out")?
    }

    pub(super) fn validate_mount(&self, proxy: &Proxy) -> Result<()> {
        let unchanged = proxy
            .mounts
            .get(&self.path)
            .is_some_and(|mount| same_mount(&self.mount, mount));
        if unchanged {
            Ok(())
        } else {
            Err("mounted directory changed or was removed".into())
        }
    }

    fn rpc(&mut self, method: &str, params: Value) -> Result<(u64, Request)> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or("MCP request ID exhausted")?;
        let request = self.request(
            Method::POST,
            Some(json!({
                "jsonrpc": "2.0", "id": id, "method": method, "params": params
            })),
        )?;
        Ok((id, request))
    }

    fn request(&self, method: Method, body: Option<Value>) -> Result<Request> {
        let mut request = Request::builder()
            .method(method)
            .uri(&self.path)
            .header(header::ACCEPT, "application/json, text/event-stream");
        if let Some(session) = &self.session {
            request = request.header(SESSION_HEADER, session);
        }
        if let Some(version) = &self.version {
            request = request.header(PROTOCOL_HEADER, version);
        }
        let body = match body {
            Some(value) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(serde_json::to_vec(&value)?)
            }
            None => Body::empty(),
        };
        Ok(request.body(body)?)
    }
}

impl Drop for Downstream {
    fn drop(&mut self) {
        if let Some(events) = self.stdio_events.take() {
            events.abort();
        }
        if self.session.is_none() {
            return;
        }
        let Ok(request) = self.request(Method::DELETE, None) else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let transports = Arc::clone(&self.transports);
        let mount = self.mount.clone();
        runtime.spawn(async move {
            let _ = timeout(CLEANUP_TIMEOUT, upstream(&transports, &mount, request)).await;
        });
    }
}

fn same_mount(previous: &Mount, current: &Mount) -> bool {
    if previous.mode() != current.mode() {
        return false;
    }
    let (Ok(previous), Ok(current)) = (previous.resolve(), current.resolve()) else {
        return false;
    };
    match (previous, current) {
        (
            Mount::Http {
                uri: previous_uri,
                headers: previous_headers,
            },
            Mount::Http {
                uri: current_uri,
                headers: current_headers,
            },
        ) => previous_uri == current_uri && previous_headers == current_headers,
        (Mount::Stdio(previous), Mount::Stdio(current)) => previous == current,
        _ => false,
    }
}

async fn response_result(response: Response, id: u64) -> Result<Value> {
    if response.status() == StatusCode::NOT_FOUND {
        return Err(
            "upstream session is unavailable; reconnect before explicitly retrying an operation"
                .into(),
        );
    }
    if !response.status().is_success() {
        return Err(format!("MCP endpoint returned HTTP {}", response.status()).into());
    }
    let is_sse = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|header| header.to_str().ok())
        .is_some_and(|value| value.split(';').next() == Some("text/event-stream"));
    let mut message = if is_sse {
        sse_response(response.into_body(), id).await?
    } else {
        serde_json::from_slice::<Value>(&to_bytes(response.into_body(), RESPONSE_LIMIT).await?)?
    };
    if message["jsonrpc"] != "2.0" || message["id"].as_u64() != Some(id) {
        return Err("invalid upstream JSON-RPC response".into());
    }
    if let Some(result) = message.get_mut("result") {
        return Ok(result.take());
    }
    let error = message["error"]["message"]
        .as_str()
        .unwrap_or("upstream RPC failed");
    Err(error.to_owned().into())
}

async fn sse_response(body: Body, id: u64) -> Result<Value> {
    let mut stream = body.into_data_stream();
    let mut line = Vec::new();
    let mut event = Vec::new();
    let mut bytes = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        bytes += chunk.len();
        if bytes > RESPONSE_LIMIT {
            return Err("upstream event stream exceeds 8 MiB".into());
        }
        for piece in chunk.split_inclusive(|byte| *byte == b'\n') {
            let Some(piece) = piece.strip_suffix(b"\n") else {
                line.extend_from_slice(piece);
                break;
            };
            line.extend_from_slice(piece);
            let value = line.strip_suffix(b"\r").unwrap_or(&line);
            if value.is_empty() && !event.is_empty() {
                let message: Value = serde_json::from_slice(&event)?;
                if message["id"].as_u64() == Some(id) {
                    return Ok(message);
                }
                event.clear();
            } else if let Some(data) = value.strip_prefix(b"data:") {
                event.extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
                event.push(b'\n');
            }
            line.clear();
        }
    }
    Err("upstream event stream ended before the RPC response".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_mount_mode_invalidates_selected_mcp() {
        let mount = Mount::Http {
            uri: "http://127.0.0.1:9/mcp".parse().unwrap(),
            headers: axum::http::HeaderMap::new(),
        };
        let locked = mount.clone().with_mode(0o500);
        assert!(same_mount(&mount, &mount));
        assert!(same_mount(&locked, &locked));
        assert!(!same_mount(&mount, &locked));
        assert!(!same_mount(&locked, &mount));
    }
}
