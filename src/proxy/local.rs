//! Common structured execution errors.
use serde_json::{Value, json};
pub(crate) fn tool_error(message: impl Into<String>) -> Value {
    json!({"content":[{"type":"text","text":message.into()}],"isError":true})
}
