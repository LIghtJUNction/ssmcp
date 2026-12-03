//! Stateless MCP transport for tools implemented on the publishing host.

use std::path::Path;

use axum::{
    body::to_bytes,
    extract::Request,
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::{
    cli,
    mcp::{protocol_version, reply, request_id, rpc_error, valid_protocol_header},
    skill,
};

const REQUEST_LIMIT: usize = 128 * 1024;

pub(super) enum Tool<'a> {
    Cli {
        program: &'a Path,
        cwd: &'a Path,
        permits: &'a Semaphore,
    },
    Skill(&'a Path),
}

pub(super) async fn forward(tool: Tool<'_>, request: Request) -> Response {
    if request.method() != Method::POST {
        return (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response();
    }
    if !valid_protocol_header(request.headers()) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Ok(body) = to_bytes(request.into_body(), REQUEST_LIMIT).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match request_id(&message) {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::ACCEPTED.into_response(),
        Err(status) => return status.into_response(),
    }
    let id = message["id"].clone();
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => {
            let Some(requested) = message["params"]["protocolVersion"].as_str() else {
                return rpc_error(id, -32602, "protocolVersion is required");
            };
            let server = match tool {
                Tool::Cli { .. } => "ssmcp-cli",
                Tool::Skill(_) => "ssmcp-skill",
            };
            json!({
                "protocolVersion": protocol_version(requested),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": server, "version": env!("CARGO_PKG_VERSION")}
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": [match tool {
            Tool::Cli { program, .. } => cli::descriptor(program),
            Tool::Skill(_) => skill::descriptor(),
        }]}),
        "tools/call" => {
            let params = &message["params"];
            let name = match &tool {
                Tool::Cli { program, .. } => cli::name(program),
                Tool::Skill(_) => "read",
            };
            if params["name"] != name {
                return rpc_error(id, -32602, "unknown tool");
            }
            let empty = json!({});
            let arguments = params.get("arguments").unwrap_or(&empty);
            let result = match tool {
                Tool::Cli {
                    program,
                    cwd,
                    permits,
                } => cli::call(program, cwd, permits, arguments).await,
                Tool::Skill(directory) => skill::call(directory, arguments).await,
            };
            match result {
                Ok(result) => result,
                Err(error) => return rpc_error(id, -32602, error),
            }
        }
        _ => return rpc_error(id, -32601, "method not found"),
    };
    reply(
        Ok(Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))),
        None,
    )
}

pub(super) fn tool_error(message: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": message.into()}], "isError": true})
}
