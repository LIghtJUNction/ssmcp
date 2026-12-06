use axum::{
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};

use crate::Result;

pub(super) const SESSION_HEADER: &str = "mcp-session-id";
pub(crate) const PROTOCOL_HEADER: &str = "mcp-protocol-version";
pub(crate) const PROTOCOLS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

pub(crate) fn valid_protocol_header(headers: &HeaderMap) -> bool {
    let mut versions = headers.get_all(PROTOCOL_HEADER).iter();
    versions
        .next()
        .is_none_or(|version| PROTOCOLS.iter().any(|supported| version == *supported))
        && versions.next().is_none()
}

pub(super) fn protocol_version(requested: &str) -> &'static str {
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

pub(super) fn new_id() -> Result<String> {
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "cannot generate session id")?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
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
