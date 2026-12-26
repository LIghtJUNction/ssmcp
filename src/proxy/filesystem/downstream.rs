//! An MCP client for an already mounted HTTP or stdio resource.

mod mirrors;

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
    mcp::{self, MODERN, PROTOCOL_HEADER, SESSION_HEADER},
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
    stdio: bool,
    mirrors: mirrors::Mirrors,
    next_id: u64,
    has_tools: bool,
    has_resources: bool,
    stdio_events: Option<JoinHandle<()>>,
}

impl Downstream {
    pub(super) async fn connect(proxy: &Arc<Proxy>, path: String) -> Result<Self> {
        let mount = proxy.mounts.get(&path).ok_or("mount not found")?.clone();
        let mut target = Self {
            transports: Arc::clone(&proxy.transports),
            stdio: matches!(mount.resolve()?, Mount::Stdio(_)),
            mount,
            session: None,
            version: None,
            path,
            mirrors: Default::default(),
            next_id: 1,
            has_tools: false,
            has_resources: false,
            stdio_events: None,
        };
        timeout(NETWORK_TIMEOUT, target.initialize())
            .await
            .map_err(|_| "MCP initialize timed out")??;
        if target.stdio {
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

    // Only this side-effect-free probe may fall back to another wire format.
    // Keep the result on the mounted provider for its entire lifetime.
    async fn initialize(&mut self) -> Result<()> {
        self.version = Some(HeaderValue::from_static(MODERN));
        let (id, request) = self.rpc("server/discover", json!({}))?;
        let response = upstream(&self.transports, &self.mount, request).await;
        if self.stdio {
            self.session = response.headers().get(SESSION_HEADER).cloned();
        }
        let requested = match negotiate(response, id, self.stdio).await? {
            Negotiated::Modern(result) => {
                self.has_tools = result["capabilities"]["tools"].is_object();
                self.has_resources = result["capabilities"]["resources"].is_object();
                return Ok(());
            }
            Negotiated::Legacy(version) => version,
        };
        self.version = None;
        let (id, request) = self.rpc(
            "initialize",
            json!({
                "protocolVersion": requested,
                "capabilities": {},
                "clientInfo": {"name": "ssmcp-filesystem", "version": env!("CARGO_PKG_VERSION")}
            }),
        )?;
        let response = upstream(&self.transports, &self.mount, request).await;
        if self.session.is_none() {
            self.session = response.headers().get(SESSION_HEADER).cloned();
        }
        let result = response_result(response, id, "initialize").await?;
        let version = result["protocolVersion"]
            .as_str()
            .filter(|version| *version == MODERN)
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
        self.mirrors = mirrors::Mirrors::default();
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
            if !self.stdio && self.modern() {
                tools.extend(
                    page.iter()
                        .filter(|tool| self.mirrors.register(tool))
                        .cloned(),
                );
            } else {
                tools.extend(page.iter().cloned());
            }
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
        let mut result = self
            .send(
                "tools/call",
                json!({"name": tool, "arguments": arguments}),
                TOOL_TIMEOUT,
            )
            .await?;
        if self.modern() {
            mcp::unwrap_result(&mut result);
        }
        Ok(result)
    }

    async fn send(&mut self, method: &str, params: Value, limit: Duration) -> Result<Value> {
        let (id, request) = self.rpc(method, params)?;
        timeout(limit, async {
            let response = upstream(&self.transports, &self.mount, request).await;
            response_result(response, id, method).await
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

    fn modern(&self) -> bool {
        self.version.as_ref().is_some_and(|v| v == MODERN)
    }

    fn rpc(&mut self, method: &str, mut params: Value) -> Result<(u64, Request)> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or("MCP request ID exhausted")?;
        if self.modern() {
            params["_meta"] = mcp::metadata("ssmcp-filesystem");
        }
        let mut request = self.request(
            Method::POST,
            Some(json!({
                "jsonrpc":"2.0","id":id,"method":method,"params":params
            })),
        )?;
        if self.modern() && !self.stdio {
            let headers = request.headers_mut();
            headers.insert(mcp::METHOD, HeaderValue::from_str(method)?);
            if let Some(name) = params["name"].as_str().or_else(|| params["uri"].as_str()) {
                headers.insert(mcp::NAME, HeaderValue::from_str(&mcp::encode_header(name))?);
                if method == "tools/call" {
                    headers.extend(self.mirrors.headers(name, &params["arguments"])?);
                }
            }
        }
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

enum Negotiated {
    Modern(Value),
    Legacy(&'static str),
}

fn common_legacy(versions: &Value) -> Result<Negotiated> {
    let list = versions
        .as_array()
        .ok_or("missing supported MCP versions")?;
    if list.iter().any(|s| s == MODERN) {
        Ok(Negotiated::Legacy(MODERN))
    } else {
        Err("downstream does not support stateless MCP 2026-07-28".into())
    }
}

async fn negotiate(response: Response, id: u64, stdio: bool) -> Result<Negotiated> {
    let status = response.status();
    let fallback = || Ok(Negotiated::Legacy(MODERN));
    if stdio
        && matches!(
            status,
            StatusCode::GATEWAY_TIMEOUT | StatusCode::BAD_GATEWAY
        )
    {
        return fallback();
    }
    let old_status = matches!(
        status,
        StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
    );
    if !status.is_success() && !old_status {
        return Err(format!("MCP discovery returned HTTP {status}").into());
    }
    let message = match read_message(response, id).await {
        Ok(v) => v,
        Err(_) if old_status => return fallback(),
        Err(e) => return Err(e),
    };
    if message["jsonrpc"] != "2.0" || message["id"].as_u64() != Some(id) {
        if old_status && message["error"]["code"].as_i64().is_none() {
            return fallback();
        }
        return Err("invalid MCP discovery response".into());
    }
    match message["error"]["code"].as_i64() {
        Some(-32022) => return common_legacy(&message["error"]["data"]["supported"]),
        Some(-32020 | -32021) => {
            return Err("upstream rejected MCP request metadata or capabilities".into());
        }
        Some(code) if stdio || old_status || matches!(code, -32602..=-32600) => {
            return fallback();
        }
        Some(_) => return Err("MCP discovery failed".into()),
        None => {}
    }
    let result = &message["result"];
    if !status.is_success() || result.get("supportedVersions").is_none() {
        // Some older providers return an empty success for unknown methods.
        return fallback();
    }
    if !result["supportedVersions"]
        .as_array()
        .is_some_and(|v| v.iter().any(|s| s == MODERN))
    {
        return common_legacy(&result["supportedVersions"]);
    }
    if !result["capabilities"].is_object()
        || result.get("resultType").is_some_and(|t| t != "complete")
    {
        return Err("invalid MCP server/discover result".into());
    }
    Ok(Negotiated::Modern(result.clone()))
}

// Keep this as an error until the filesystem has evicted the failed provider.
// Never forward free-form RPC messages or data in a parameter diagnostic.
#[derive(Debug)]
struct InvalidToolParams(&'static str);

impl std::fmt::Display for InvalidToolParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[INVALID_ARGUMENT] upstream tools/call (-32602): {}",
            self.0
        )
    }
}

impl std::error::Error for InvalidToolParams {}

pub(super) fn tool_failure(error: crate::Error) -> Result<Value> {
    let Some(params) = error.downcast_ref::<InvalidToolParams>() else {
        return Err(error);
    };
    Ok(json!({
        "isError": true,
        "content": [{"type": "text", "text": params.to_string()}],
        "structuredContent": {
            "error_code": "INVALID_ARGUMENT", "stage": "upstream.tools/call",
            "rpc_code": -32602, "reason": params.0
        }
    }))
}

async fn response_result(response: Response, id: u64, method: &str) -> Result<Value> {
    if response.status() == StatusCode::NOT_FOUND {
        return Err(
            "upstream session is unavailable; reconnect before explicitly retrying an operation"
                .into(),
        );
    }
    if !response.status().is_success() {
        return Err(format!("MCP endpoint returned HTTP {}", response.status()).into());
    }
    let mut message = read_message(response, id).await?;
    if message["jsonrpc"] != "2.0" || message["id"].as_u64() != Some(id) {
        return Err("invalid upstream JSON-RPC response".into());
    }
    if let Some(result) = message.get_mut("result") {
        if result.get("resultType").is_some_and(|t| t != "complete") {
            return Err("unsupported upstream MCP result type".into());
        }
        return Ok(result.take());
    }
    if method == "tools/call" && message["error"]["code"].as_i64() == Some(-32602) {
        let error = &message["error"];
        let reason = match error["data"]["reason"]
            .as_str()
            .or_else(|| error["message"].as_str())
        {
            Some("UNKNOWN_TOOL" | "Unknown tool") => "UNKNOWN_TOOL",
            Some("MISSING_TOOL_NAME" | "Missing tool name") => "MISSING_TOOL_NAME",
            Some("INVALID_TOOL_ARGUMENTS" | "Invalid tool arguments") => "INVALID_TOOL_ARGUMENTS",
            _ => "INVALID_PARAMS",
        };
        return Err(InvalidToolParams(reason).into());
    }
    let error = message["error"]["message"]
        .as_str()
        .unwrap_or("upstream RPC failed");
    Err(error.to_owned().into())
}

async fn read_message(response: Response, id: u64) -> Result<Value> {
    let is_sse = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|header| header.to_str().ok())
        .is_some_and(|value| value.split(';').next() == Some("text/event-stream"));
    if is_sse {
        sse_response(response.into_body(), id).await
    } else {
        Ok(serde_json::from_slice::<Value>(
            &to_bytes(response.into_body(), RESPONSE_LIMIT).await?,
        )?)
    }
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

    #[tokio::test]
    async fn tool_param_diagnostics_are_scoped_and_allowlisted() {
        let response = |body: Value| Response::new(Body::from(body.to_string()));
        for (error, reason) in [
            (
                json!({"code":-32602,"message":"Unknown tool"}),
                "UNKNOWN_TOOL",
            ),
            (
                json!({"code":-32602,"message":"INVALID_ARGUMENT"}),
                "INVALID_PARAMS",
            ),
            (
                json!({"code":-32602,"message":"Missing tool name"}),
                "MISSING_TOOL_NAME",
            ),
            (
                json!({"code":-32602,"message":"private input","data":{
                    "reason":"INVALID_TOOL_ARGUMENTS","stderr":"private detail"
                }}),
                "INVALID_TOOL_ARGUMENTS",
            ),
            (
                json!({"code":-32602,"message":"private input","data":{
                    "reason":"UNKNOWN_TOOL: private detail"
                }}),
                "INVALID_PARAMS",
            ),
        ] {
            let body = json!({"jsonrpc":"2.0","id":1,"error":error});
            let failure = response_result(response(body), 1, "tools/call")
                .await
                .unwrap_err();
            let result = tool_failure(failure).unwrap();
            assert_eq!(result["isError"], true);
            assert_eq!(
                result["structuredContent"],
                json!({
                    "error_code":"INVALID_ARGUMENT","stage":"upstream.tools/call",
                    "rpc_code":-32602,"reason":reason
                })
            );
            assert_eq!(
                result["content"][0]["text"],
                format!("[INVALID_ARGUMENT] upstream tools/call (-32602): {reason}")
            );
            assert!(!result.to_string().contains("private"));
        }
        let body =
            json!({"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"Invalid params"}});
        for (method, id) in [("tools/list", 1), ("tools/call", 2)] {
            assert!(
                response_result(response(body.clone()), id, method)
                    .await
                    .or_else(tool_failure)
                    .is_err()
            );
        }
        let existing = json!({"isError":true,"structuredContent":{"error_code":"CONTROL_BUSY"}});
        let body = json!({"jsonrpc":"2.0","id":1,"result":existing});
        assert_eq!(
            response_result(response(body), 1, "tools/call")
                .await
                .unwrap(),
            existing
        );
    }

    #[tokio::test]
    async fn discovery_retries_only_compatibility_failures() {
        fn response(status: u16, error: Value) -> Response {
            Response::builder()
                .status(status)
                .body(Body::from(
                    json!({"jsonrpc":"2.0","id":1,"error":error}).to_string(),
                ))
                .unwrap()
        }
        let older = json!({"code":-32022,"data":{"supported":["2025-03-26","2025-06-18"]}});
        assert!(
            negotiate(response(400, older), 1, false)
                .await
                .is_err()
        );
        let modern_fallback = json!({"code":-32022,"data":{"supported":[MODERN]}});
        assert!(matches!(
            negotiate(response(400, modern_fallback), 1, false).await.unwrap(),
            Negotiated::Legacy("2026-07-28")
        ));
        let incompatible = json!({"code":-32022,"data":{"supported":["2099-01-01"]}});
        assert!(
            negotiate(response(400, incompatible), 1, false)
                .await
                .is_err()
        );
        for (status, code) in [
            (400, -32020),
            (400, -32021),
            (401, -32601),
            (403, -32601),
            (503, -32601),
        ] {
            assert!(
                negotiate(response(status, json!({"code":code})), 1, false)
                    .await
                    .is_err()
            );
        }
        assert!(matches!(
            negotiate(response(200, json!({"code":-32002})), 1, true)
                .await
                .unwrap(),
            Negotiated::Legacy("2026-07-28")
        ));
    }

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
