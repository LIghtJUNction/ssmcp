//! Common structured execution errors.
use serde_json::{Value, json};
pub(super) fn tool_error(message: impl Into<String>) -> Value {
    json!({"content":[{"type":"text","text":message.into()}],"isError":true})
}
