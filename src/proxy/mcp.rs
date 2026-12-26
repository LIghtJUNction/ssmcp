pub(crate) mod terminal;

use axum::{
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};

use crate::Result;

pub(super) const SESSION_HEADER: &str = "mcp-session-id";
pub(crate) const PROTOCOL_HEADER: &str = "mcp-protocol-version";
// Only these revisions use initialize. Never negotiate a stateless revision in a handshake.
pub(crate) const PROTOCOLS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

pub(crate) const MODERN: &str = "2026-07-28";
pub(crate) const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
pub(crate) const METHOD: &str = "mcp-method";
pub(crate) const NAME: &str = "mcp-name";
const CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";

pub(crate) fn versions() -> Value {
    json!(std::iter::once(MODERN).chain(PROTOCOLS).collect::<Vec<_>>())
}

pub(crate) fn metadata(client: &str) -> Value {
    json!({
        (VERSION_KEY): MODERN, (CAPABILITIES): {},
        "io.modelcontextprotocol/clientInfo":{"name":client,"version":env!("CARGO_PKG_VERSION")}
    })
}

pub(crate) fn encode_header(value: &str) -> String {
    if value.trim() != value
        || (value.starts_with("=?base64?") && value.ends_with("?="))
        || !value
            .bytes()
            .all(|c| c.is_ascii_graphic() || c == b' ' || c == b'\t')
    {
        format!(
            "=?base64?{}?=",
            data_encoding::BASE64.encode(value.as_bytes())
        )
    } else {
        value.to_owned()
    }
}

fn matches_header(headers: &HeaderMap, key: &str, expected: &str) -> bool {
    let mut values = headers.get_all(key).iter();
    let Some(value) = values.next().and_then(|v| v.to_str().ok()) else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    if key == NAME
        && let Some(encoded) = value
            .strip_prefix("=?base64?")
            .and_then(|s| s.strip_suffix("?="))
    {
        return data_encoding::BASE64
            .decode(encoded.as_bytes())
            .is_ok_and(|v| v == expected.as_bytes());
    }
    value == expected
}

fn failure(rpc: &Value, code: i32, message: &str, data: Option<Value>) -> Box<Response> {
    let mut error = json!({"code":code,"message":message});
    if let Some(data) = data {
        error["data"] = data;
    }
    let mut body = json!({"jsonrpc":"2.0","error":error});
    if let Some(id) = rpc.get("id") {
        body["id"] = id.clone();
    }
    let mut response = reply(Ok(Some(body)), None);
    *response.status_mut() = if code == -32601 {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::BAD_REQUEST
    };
    Box::new(response)
}

/// Select the wire format before dispatch. An ordinary legacy _meta (e.g. a
/// progress token) is not a modern request. Never attach a modern call to a
/// legacy session or let metadata override that session's working directory.
pub(crate) fn modern(headers: &HeaderMap, rpc: &Value) -> std::result::Result<bool, Box<Response>> {
    validate_modern(headers, rpc, false)
}

/// Only the relay can consume a platform file reference.
pub(crate) fn modern_relay(
    headers: &HeaderMap,
    rpc: &Value,
) -> std::result::Result<bool, Box<Response>> {
    validate_modern(headers, rpc, true)
}

fn validate_modern(
    headers: &HeaderMap,
    rpc: &Value,
    relay: bool,
) -> std::result::Result<bool, Box<Response>> {
    let method = rpc["method"].as_str().unwrap_or_default();
    let meta = &rpc["params"]["_meta"];
    if method != "server/discover"
        && !headers.contains_key(METHOD)
        && !headers.contains_key(NAME)
        && meta.get(VERSION_KEY).is_none()
        && meta.get(CAPABILITIES).is_none()
        && valid_protocol_header(headers)
    {
        return Ok(false);
    }
    let invalid = || failure(rpc, -32602, "Invalid MCP request metadata", None);
    let mismatch = || {
        failure(
            rpc,
            -32020,
            "MCP headers missing or inconsistent with request",
            None,
        )
    };
    let version = meta[VERSION_KEY].as_str().ok_or_else(invalid)?;
    if !meta[CAPABILITIES].is_object() {
        return Err(invalid());
    }
    if !matches_header(headers, PROTOCOL_HEADER, version)
        || !matches_header(headers, METHOD, method)
    {
        return Err(mismatch());
    }
    if version != MODERN {
        return Err(failure(
            rpc,
            -32022,
            "Unsupported protocol version",
            Some(json!({"requested":version,"supported":versions()})),
        ));
    }
    let field = match method {
        "tools/call" | "prompts/get" => Some("name"),
        "resources/read" => Some("uri"),
        _ => None,
    };
    if let Some(field) = field {
        let value = rpc["params"][field].as_str().ok_or_else(invalid)?;
        if !matches_header(headers, NAME, value) {
            return Err(mismatch());
        }
    } else if headers.contains_key(NAME) {
        return Err(mismatch());
    }
    if headers.contains_key(SESSION_HEADER) || request_id(rpc).is_err() || rpc.get("id").is_none() {
        return Err(failure(
            rpc,
            -32600,
            "Expected a stateless JSON-RPC request",
            None,
        ));
    }
    match method {
        "server/discover" | "tools/list" => Ok(true),
        "tools/call"
            if matches!(rpc["params"]["name"].as_str(), Some("shell" | "wait_event"))
                || (relay && rpc["params"]["name"] == "receive_file") =>
        {
            Ok(true)
        }
        "tools/call" => Err(failure(rpc, -32602, "Unknown tool", None)),
        _ => Err(failure(rpc, -32601, "Method not found", None)),
    }
}

/// Branding is advertised on discovery and modern initialization. An embedded
/// project PNG avoids credential-bearing fetches, host-header-derived URLs, and
/// per-operation icon traffic. Older protocol revisions keep their original shape.
pub(crate) fn server_info(branded: bool) -> Value {
    if !branded {
        return json!({"name":"ssmcp-filesystem","version":env!("CARGO_PKG_VERSION")});
    }
    static BRAND: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    BRAND.get_or_init(|| json!({
        "name":"ssmcp-filesystem",
        "version":env!("CARGO_PKG_VERSION"),
        "title":"SSMCP",
        "description":"Secure Sharing MCP: access explicitly authorized mounted resources.",
        "websiteUrl":"https://github.com/LIghtJUNction/ssmcp",
        "icons":[{
            "src":format!("data:image/png;base64,{}", data_encoding::BASE64.encode(include_bytes!("../../website/ssmcp-icon.png"))),
            "mimeType":"image/png",
            "sizes":["256x256"]
        }]
    })).clone()
}

pub(crate) fn discover() -> Value {
    json!({"supportedVersions":versions(),"capabilities":{"tools":{}}})
}

// Remove only hop-specific fields. Tool-provided metadata must survive
// both a version change and a second hop through the device relay.
pub(crate) fn unwrap_result(result: &mut Value) {
    if let Some(fields) = result.as_object_mut() {
        fields.remove("resultType");
        if let Some(meta) = fields.get_mut("_meta").and_then(Value::as_object_mut)
            && meta.remove("io.modelcontextprotocol/serverInfo").is_some()
            && meta.is_empty()
        {
            fields.remove("_meta");
        }
    }
}

pub(crate) fn success(rpc: &Value, mut result: Value) -> Response {
    if rpc["params"]["_meta"][VERSION_KEY] == MODERN {
        if !result.is_object() {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        if !result["_meta"].is_object() {
            result["_meta"] = json!({});
        }
        result["resultType"] = json!("complete");
        let discovery = matches!(
            rpc["method"].as_str(),
            Some("server/discover" | "tools/list")
        );
        result["_meta"]["io.modelcontextprotocol/serverInfo"] = server_info(discovery);
        if discovery {
            result["cacheScope"] = json!("private");
            result["ttlMs"] = json!(0);
        }
    }
    reply(
        Ok(Some(
            json!({"jsonrpc":"2.0","id":rpc["id"],"result":result}),
        )),
        None,
    )
}

pub(crate) fn valid_protocol_header(headers: &HeaderMap) -> bool {
    let mut versions = headers.get_all(PROTOCOL_HEADER).iter();
    versions.next().is_none_or(|version| {
        version == MODERN || PROTOCOLS.iter().any(|supported| version == *supported)
    }) && versions.next().is_none()
}

pub(crate) fn protocol_version(requested: &str) -> &'static str {
    PROTOCOLS
        .into_iter()
        .find(|version| *version == requested)
        .unwrap_or(PROTOCOLS[0])
}

pub(super) fn rpc_error(id: Value, code: i32, message: &str) -> Response {
    reply(
        Ok(Some(json!({
            "jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}
        }))),
        None,
    )
}

pub(super) fn session_id(headers: &HeaderMap) -> std::result::Result<Option<String>, StatusCode> {
    let mut values = headers.get_all(SESSION_HEADER).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    let id = value.to_str().map_err(|_| StatusCode::BAD_REQUEST)?;
    if id.is_empty() || values.next().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(Some(id.to_owned()))
}

pub(crate) fn new_id() -> Result<String> {
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "cannot generate session id")?;
    Ok(data_encoding::HEXLOWER.encode(&bytes))
}

pub(crate) fn request_id(message: &Value) -> std::result::Result<Option<String>, StatusCode> {
    if message["jsonrpc"] != "2.0" {
        return Err(StatusCode::BAD_REQUEST);
    }
    let id = message.get("id");
    if id.is_some_and(|id| !(id.is_string() || id.is_i64() || id.is_u64())) {
        return Err(StatusCode::BAD_REQUEST);
    }
    if message["method"].is_string() {
        Ok(id.map(Value::to_string))
    } else if id.is_some() && (message.get("result").is_some() || message.get("error").is_some()) {
        Ok(None)
    } else {
        Err(StatusCode::BAD_REQUEST)
    }
}

pub(crate) fn reply(
    result: std::result::Result<Option<Value>, StatusCode>,
    id: Option<String>,
) -> Response {
    match result {
        Ok(Some(message)) => {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::CONTENT_TYPE,
                "application/json".parse().expect("valid MIME type"),
            );
            if let Some(id) = id {
                headers.insert(SESSION_HEADER, id.parse().expect("hex session id"));
            }
            (headers, message.to_string()).into_response()
        }
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(status) => status.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn branding_is_static_png_and_discovery_only() {
        let brand = server_info(true);
        assert_eq!(brand["title"], "SSMCP");
        assert_eq!(
            brand["websiteUrl"],
            "https://github.com/LIghtJUNction/ssmcp"
        );
        assert_eq!(brand["icons"][0]["mimeType"], "image/png");
        let png = data_encoding::BASE64
            .decode(
                brand["icons"][0]["src"]
                    .as_str()
                    .unwrap()
                    .strip_prefix("data:image/png;base64,")
                    .unwrap()
                    .as_bytes(),
            )
            .unwrap();
        assert_eq!(png, include_bytes!("../../website/ssmcp-icon.png"));
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 256);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 256);
        let plain = server_info(false);
        assert_eq!(
            plain,
            json!({"name":"ssmcp-filesystem","version":env!("CARGO_PKG_VERSION")})
        );
        for method in ["server/discover", "tools/list", "tools/call"] {
            let rpc = json!({"jsonrpc":"2.0","id":1,"method":method,
                "params":{"_meta":{(VERSION_KEY):MODERN}}});
            let response = success(&rpc, json!({"fixture":true}));
            let body = axum::body::to_bytes(response.into_body(), 32 * 1024)
                .await
                .unwrap();
            let value: Value = serde_json::from_slice(&body).unwrap();
            let result = &value["result"];
            assert_eq!(
                &result["_meta"]["io.modelcontextprotocol/serverInfo"],
                if method == "tools/call" {
                    &plain
                } else {
                    &brand
                }
            );
            assert_eq!(result["fixture"], true);
        }
    }

    #[test]
    fn dual_mode_stateless_and_legacy_protocols_are_accepted() {
        assert_eq!(
            versions(),
            json!([MODERN, "2025-11-25", "2025-06-18", "2025-03-26"])
        );
        for version in PROTOCOLS {
            assert_eq!(protocol_version(version), version);
        }
        assert_eq!(protocol_version(MODERN), "2025-11-25");
        assert_eq!(protocol_version("future"), "2025-11-25");
        let legacy_rpc = json!({"method":"tools/list","params":{"_meta":{"progressToken":123}}});
        assert!(!modern(&HeaderMap::new(), &legacy_rpc).unwrap());
        let mut headers = HeaderMap::new();
        assert!(valid_protocol_header(&headers));
        headers.insert(PROTOCOL_HEADER, "2025-11-25".parse().unwrap());
        assert!(valid_protocol_header(&headers));
        headers.insert(PROTOCOL_HEADER, MODERN.parse().unwrap());
        headers.insert(METHOD, "server/discover".parse().unwrap());
        let rpc = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "server/discover",
            "params": {"_meta": {(VERSION_KEY): MODERN, (CAPABILITIES): {}}}
        });
        assert!(modern(&headers, &rpc).unwrap());
        headers.insert(SESSION_HEADER, "legacy-session".parse().unwrap());
        assert!(modern(&headers, &rpc).is_err());
    }

    #[test]
    fn mirrored_names_are_decoded_once_and_duplicates_rejected() {
        for value in ["shell", "资源/一", "=?base64?YQ==?=", " a "] {
            let mut headers = HeaderMap::new();
            let encoded = encode_header(value);
            headers.insert(NAME, encoded.parse().unwrap());
            assert!(matches_header(&headers, NAME, value));
            headers.append(NAME, encoded.parse().unwrap());
            assert!(!matches_header(&headers, NAME, value));
        }
    }
}
