//! Wire-level MCP response builders, node redaction, and site guide loading for access routing.
use super::super::hosts::{output, tool_error};
use super::cloud;
use crate::proxy::mcp::{self, reply};
use axum::{http::StatusCode, response::Response};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::io::Read;

// Transport availability is separate from an authorization decision. Callers
// that do not schedule resumable work still receive the original tool response.
pub(in crate::tunnel::server) struct AccessError {
    pub(in crate::tunnel::server) response: Value,
    pub(in crate::tunnel::server) retryable: bool,
}

impl From<Value> for AccessError {
    fn from(response: Value) -> Self {
        Self {
            response,
            retryable: false,
        }
    }
}

impl AccessError {
    pub(super) fn service(status: StatusCode, message: &str) -> Self {
        Self {
            response: tool_error(message),
            retryable: matches!(
                status,
                StatusCode::REQUEST_TIMEOUT
                    | StatusCode::TOO_MANY_REQUESTS
                    | StatusCode::BAD_GATEWAY
                    | StatusCode::SERVICE_UNAVAILABLE
                    | StatusCode::GATEWAY_TIMEOUT
            ),
        }
    }
}

const MAX_GUIDE: u64 = 64 * 1024;

pub(super) fn site_guide() -> std::io::Result<String> {
    let Some(path) =
        std::env::var_os("SSMCP_AGENTS_FILE").or_else(|| std::env::var_os("SSMCP_SKILLS_FILE"))
    else {
        return Ok(crate::proxy::DEFAULT_SKILLS.to_owned());
    };
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(crate::proxy::DEFAULT_SKILLS.to_owned());
        }
        Err(error) => return Err(error),
    };
    let mut text = String::new();
    file.take(MAX_GUIDE + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_GUIDE || text.trim().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid AGENTS.md",
        ));
    }
    Ok(text)
}

// The FUSE adapter is Linux-only. These are the Linux errno wire values,
// independent of the OS hosting the relay (including Windows).
pub(super) fn system_file_error(message: &str, errno: u32) -> Value {
    let mut result = tool_error(message);
    result["structuredContent"] = json!({"errno":errno});
    result
}

pub(super) fn random_id(prefix: &str) -> Result<String, StatusCode> {
    let mut bytes = [0; 24];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(format!(
        "{prefix}{}",
        data_encoding::HEXLOWER.encode(&bytes)
    ))
}

pub(super) fn node_mode(node: &Value) -> Option<u16> {
    if !matches!(node["kind"].as_str(), Some("file" | "directory")) {
        return None;
    }
    let value = node["mode"].as_str()?;
    (value.len() == 4
        && value.starts_with('0')
        && value.bytes().all(|byte| (b'0'..=b'7').contains(&byte)))
    .then(|| u16::from_str_radix(value, 8).ok())
    .flatten()
}

pub(super) fn redact_unreadable_descriptors(node: &mut Value) {
    if node_mode(node).is_some_and(|mode| mode & 0o400 != 0) {
        return;
    }
    if let Some(fields) = node.as_object_mut() {
        for field in ["description", "inputSchema", "outputSchema"] {
            fields.remove(field);
        }
    }
}

pub(super) fn shell_tools(root: bool) -> Value {
    let mut tool = crate::shell_program::tool();
    super::super::transfer::decorate_shell(&mut tool);
    tool["description"] = json!(format!(
        "{} {}",
        cloud::INSTRUCTIONS,
        tool["description"].as_str().unwrap_or_default()
    ));
    let mut tools = vec![tool];
    if root {
        tools.push(super::super::transfer::receive_descriptor());
    }
    tools.push(super::super::transfer::wait_event_descriptor());
    json!({"tools":tools})
}

pub(super) fn directory_entry(name: &str, path: &str) -> Value {
    json!({"name":name,"path":path,"kind":"directory","mode":"0555"})
}

pub(super) fn rpc_result(rpc: &Value, result: Value, session: Option<String>) -> Response {
    if session.is_none() {
        return mcp::success(rpc, result);
    }
    reply(
        Ok(Some(
            json!({"jsonrpc":"2.0","id":rpc["id"],"result":result}),
        )),
        session,
    )
}

pub(super) fn rpc_failure(rpc: &Value, message: &str) -> Response {
    reply(
        Ok(Some(
            json!({"jsonrpc":"2.0","id":rpc["id"],"error":{"code":-32600,"message":message}}),
        )),
        None,
    )
}

pub(super) fn denied(mut decision: Value) -> Value {
    if decision["status"].is_null() {
        decision["status"] = json!("permission_denied");
    }
    let message = decision["reason"].as_str().unwrap_or("Permission denied");
    let mut result = output(decision.clone());
    result["isError"] = json!(true);
    if decision["url"].is_null() {
        result["content"] = json!([{"type":"text","text":message}]);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_mode_parses_only_valid_octal_file_or_directory_modes() {
        assert_eq!(
            node_mode(&json!({"kind": "file", "mode": "0400"})),
            Some(0o400)
        );
        assert_eq!(
            node_mode(&json!({"kind": "directory", "mode": "0755"})),
            Some(0o755)
        );
        assert_eq!(node_mode(&json!({"kind": "other", "mode": "0400"})), None);
        assert_eq!(node_mode(&json!({"kind": "file", "mode": "0899"})), None);
        assert_eq!(node_mode(&json!({"kind": "file", "mode": "400"})), None);
    }

    #[test]
    fn redact_unreadable_descriptors_keeps_readable_and_strips_exec_only() {
        let mut readable =
            json!({"kind": "file", "mode": "0500", "description": "ok", "inputSchema": {}});
        redact_unreadable_descriptors(&mut readable);
        assert_eq!(readable["description"], "ok");

        let mut exec_only = json!({"kind": "file", "mode": "0100", "description": "secret", "inputSchema": {}, "outputSchema": {}});
        redact_unreadable_descriptors(&mut exec_only);
        assert!(exec_only.get("description").is_none());
        assert!(exec_only.get("inputSchema").is_none());
        assert!(exec_only.get("outputSchema").is_none());
    }

    #[test]
    fn denied_sets_default_status_and_error_flag() {
        let resp = denied(json!({"reason": "nope"}));
        assert_eq!(resp["isError"], true);
        assert_eq!(resp["structuredContent"]["status"], "permission_denied");
        assert_eq!(resp["content"][0]["text"], "nope");
    }
}
