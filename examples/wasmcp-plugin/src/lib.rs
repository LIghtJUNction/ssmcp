//! Reference `wasmcp:mcp-v20251125/tools@0.1.1` server-side meta-tool component for SSMCP.
//!
//! Build with:
//! ```sh
//! cargo build --manifest-path examples/wasmcp-plugin/Cargo.toml \
//!   --release --target wasm32-wasip2
//! ```

mod bindings {
    wit_bindgen::generate!({
        path: "../../wit/wasmcp",
        world: "tool-plugin",
        generate_all,
    });
}

use bindings::exports::wasmcp::mcp_v20251125::tools::Guest;
use bindings::wasmcp::mcp_v20251125::mcp::{
    CallToolRequest, CallToolResult, ContentBlock, ErrorCode, ListToolsRequest, ListToolsResult,
    TextContent, TextData, Tool, ToolAnnotations, ToolOptions,
};
use bindings::wasmcp::mcp_v20251125::server_handler::MessageContext;
use serde_json::{Value, json};

struct ExampleTools;

impl Guest for ExampleTools {
    fn list_tools(
        _ctx: MessageContext,
        _request: ListToolsRequest,
    ) -> Result<ListToolsResult, ErrorCode> {
        Ok(ListToolsResult {
            meta: None,
            next_cursor: None,
            tools: vec![
                Tool {
                    name: "calc".to_owned(),
                    input_schema: json!({
                        "type": "object",
                        "properties": {
                            "op": {
                                "type": "string",
                                "enum": ["add", "sub", "mul", "div"],
                                "description": "Arithmetic operation"
                            },
                            "a": { "type": "number" },
                            "b": { "type": "number" }
                        },
                        "required": ["op", "a", "b"],
                        "additionalProperties": false
                    })
                    .to_string(),
                    options: Some(ToolOptions {
                        meta: None,
                        icons: None,
                        title: Some("Calculator".to_owned()),
                        description: Some(
                            "Evaluate a bounded arithmetic operation inside the Wasm sandbox"
                                .to_owned(),
                        ),
                        output_schema: None,
                        annotations: Some(ToolAnnotations {
                            title: Some("Calculator".to_owned()),
                            read_only_hint: Some(true),
                            destructive_hint: Some(false),
                            idempotent_hint: Some(true),
                            open_world_hint: Some(false),
                        }),
                    }),
                },
                Tool {
                    name: "json_extract".to_owned(),
                    input_schema: json!({
                        "type": "object",
                        "properties": {
                            "input": { "type": "string", "description": "JSON document text" },
                            "pointer": { "type": "string", "description": "RFC 6901 JSON Pointer, e.g. /user/name" }
                        },
                        "required": ["input", "pointer"],
                        "additionalProperties": false
                    })
                    .to_string(),
                    options: Some(ToolOptions {
                        meta: None,
                        icons: None,
                        title: Some("JSON Pointer Extract".to_owned()),
                        description: Some(
                            "Extract a value from a JSON string using an RFC 6901 JSON Pointer"
                                .to_owned(),
                        ),
                        output_schema: None,
                        annotations: Some(ToolAnnotations {
                            title: Some("JSON Pointer Extract".to_owned()),
                            read_only_hint: Some(true),
                            destructive_hint: Some(false),
                            idempotent_hint: Some(true),
                            open_world_hint: Some(false),
                        }),
                    }),
                },
            ],
        })
    }

    fn call_tool(
        _ctx: MessageContext,
        request: CallToolRequest,
    ) -> Result<Option<CallToolResult>, ErrorCode> {
        match request.name.as_str() {
            "calc" => Ok(Some(run_calc(request.arguments.as_deref()))),
            "json_extract" => Ok(Some(run_json_extract(request.arguments.as_deref()))),
            _ => Ok(None),
        }
    }
}

fn run_calc(raw: Option<&str>) -> CallToolResult {
    let args: Value = match raw.map(serde_json::from_str).transpose() {
        Ok(Some(value)) => value,
        Ok(None) => return error_result("missing arguments"),
        Err(error) => return error_result(&format!("invalid JSON arguments: {error}")),
    };
    let Some(op) = args.get("op").and_then(Value::as_str) else {
        return error_result("missing string parameter 'op'");
    };
    let (Some(a), Some(b)) = (
        args.get("a").and_then(Value::as_f64),
        args.get("b").and_then(Value::as_f64),
    ) else {
        return error_result("parameters 'a' and 'b' must be finite numbers");
    };
    if !a.is_finite() || !b.is_finite() {
        return error_result("parameters 'a' and 'b' must be finite numbers");
    }
    let result = match op {
        "add" => a + b,
        "sub" => a - b,
        "mul" => a * b,
        "div" => {
            if b == 0.0 {
                return error_result("division by zero");
            }
            a / b
        }
        other => return error_result(&format!("unsupported op '{other}'")),
    };
    if !result.is_finite() {
        return error_result("arithmetic overflow");
    }
    ok_result(
        result.to_string(),
        Some(json!({ "op": op, "a": a, "b": b, "result": result })),
    )
}

fn run_json_extract(raw: Option<&str>) -> CallToolResult {
    let args: Value = match raw.map(serde_json::from_str).transpose() {
        Ok(Some(value)) => value,
        Ok(None) => return error_result("missing arguments"),
        Err(error) => return error_result(&format!("invalid JSON arguments: {error}")),
    };
    let Some(input) = args.get("input").and_then(Value::as_str) else {
        return error_result("missing string parameter 'input'");
    };
    let Some(pointer) = args.get("pointer").and_then(Value::as_str) else {
        return error_result("missing string parameter 'pointer'");
    };
    let doc: Value = match serde_json::from_str(input) {
        Ok(value) => value,
        Err(error) => return error_result(&format!("invalid input JSON: {error}")),
    };
    let Some(found) = doc.pointer(pointer) else {
        return error_result(&format!("pointer '{pointer}' not found"));
    };
    ok_result(
        found.to_string(),
        Some(json!({ "pointer": pointer, "value": found })),
    )
}

fn ok_result(text: String, structured: Option<Value>) -> CallToolResult {
    CallToolResult {
        meta: None,
        content: vec![ContentBlock::Text(TextContent {
            text: TextData::Text(text),
            options: None,
        })],
        is_error: Some(false),
        structured_content: structured.map(|value| value.to_string()),
    }
}

fn error_result(message: &str) -> CallToolResult {
    CallToolResult {
        meta: None,
        content: vec![ContentBlock::Text(TextContent {
            text: TextData::Text(message.to_owned()),
            options: None,
        })],
        is_error: Some(true),
        structured_content: None,
    }
}

bindings::export!(ExampleTools with_types_in bindings);
