//! Resolve HTTP tool parameter headers when reading the tool list.
use std::{collections::HashMap, sync::Arc};

use axum::http::{HeaderMap, HeaderName};
use serde_json::Value;

use crate::{Result, proxy::mcp::encode_header};

type Fields = HashMap<HeaderName, (Vec<Arc<str>>, String)>;

#[derive(Default)]
pub(super) struct Mirrors(HashMap<String, Fields>);

impl Mirrors {
    pub(super) fn register(&mut self, tool: &Value) -> bool {
        let Some(name) = tool["name"].as_str() else {
            return false;
        };
        self.0.remove(name);
        let mut fields = Fields::new();
        if let Err(reason) = scan(&tool["inputSchema"], &mut Vec::new(), true, &mut fields) {
            eprintln!("ssmcp: ignoring tool {name:?}: invalid x-mcp-header ({reason})");
            return false;
        }
        if !fields.is_empty() {
            self.0.insert(name.to_owned(), fields);
        }
        true
    }

    pub(super) fn headers(&self, name: &str, args: &Value) -> Result<HeaderMap> {
        let mut headers = HeaderMap::new();
        let Some(fields) = self.0.get(name) else {
            return Ok(headers);
        };
        for (header, (path, kind)) in fields {
            let value = path.iter().fold(args, |v, key| &v[key.as_ref()]);
            let text = match (kind.as_str(), value) {
                (_, Value::Null) => continue,
                ("string", Value::String(s)) => encode_header(s),
                ("boolean", Value::Bool(b)) => b.to_string(),
                ("integer", Value::Number(n)) => {
                    let n = n
                        .as_f64()
                        .filter(|n| n.fract() == 0.0 && n.abs() < (1_u64 << 53) as f64)
                        .ok_or("MCP header requires a safe integer")?;
                    (n as i64).to_string()
                }
                _ => return Err("MCP header argument does not match its declared type".into()),
            };
            headers.try_insert(header.clone(), text.parse()?)?;
        }
        Ok(headers)
    }
}

// Inspect other schema branches too: a misplaced annotation invalidates the tool.
fn scan(
    schema: &Value,
    path: &mut Vec<Arc<str>>,
    reachable: bool,
    fields: &mut Fields,
) -> std::result::Result<(), &'static str> {
    if let Some(array) = schema.as_array() {
        for item in array {
            scan(item, path, false, fields)?;
        }
    }
    let Some(obj) = schema.as_object() else {
        return Ok(());
    };
    if let Some(suffix) = obj.get("x-mcp-header") {
        if !reachable || path.is_empty() {
            return Err("expected a static property path");
        }
        let suffix = suffix
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("empty or non-string name")?;
        let header = HeaderName::from_bytes(format!("mcp-param-{suffix}").as_bytes())
            .map_err(|_| "invalid header name")?;
        let Some(kind @ ("string" | "integer" | "boolean")) = schema["type"].as_str() else {
            return Err("unsupported type");
        };
        if fields
            .insert(header, (path.clone(), kind.to_owned()))
            .is_some()
        {
            return Err("duplicate header name");
        }
    }
    for (key, child) in obj {
        match (key.as_str(), child) {
            ("properties", Value::Object(props)) => {
                for (name, property) in props {
                    path.push(Arc::from(name.as_str()));
                    scan(property, path, reachable, fields)?;
                    path.pop();
                }
            }
            (
                "$defs" | "definitions" | "patternProperties" | "dependentSchemas",
                Value::Object(map),
            ) => {
                for sub in map.values() {
                    scan(sub, path, false, fields)?;
                }
            }
            ("examples" | "default" | "enum" | "const", _) => {}
            _ => scan(child, path, false, fields)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nested_parameters_preserve_types_and_omit_missing_values() {
        let mut mirrors = Mirrors::default();
        assert!(
            mirrors.register(&json!({"name":"run","inputSchema":{"properties":{
                "options":{"type":"object","properties":{
                    "a/b":{"type":"string","x-mcp-header":"Region"},
                    "size":{"type":"integer","x-mcp-header":"Size"},
                    "live":{"type":"boolean","x-mcp-header":"Live"}
                }}
            }}}))
        );
        let args = json!({"options":{"a/b":" padded ","size":-7.0,"live":false}});
        let headers = mirrors.headers("run", &args).unwrap();
        assert_eq!(headers["mcp-param-region"], "=?base64?IHBhZGRlZCA=?=");
        assert_eq!(headers["mcp-param-size"], "-7");
        assert_eq!(headers["mcp-param-live"], "false");
        assert!(
            mirrors
                .headers("run", &json!({"options":{"size":null}}))
                .unwrap()
                .is_empty()
        );
        for size in [json!(9007199254740992_i64), json!(1.2), json!("7")] {
            assert!(
                mirrors
                    .headers("run", &json!({"options":{"size":size}}))
                    .is_err()
            );
        }
    }

    #[test]
    fn invalid_tool_does_not_hide_other_tools() {
        let mut mirrors = Mirrors::default();
        let field = json!({"type":"string","x-mcp-header":"Region"});
        for schema in [
            field.clone(),
            json!({"properties":{"a":field,"b":{"type":"boolean","x-mcp-header":"REGION"}}}),
            json!({"properties":{"a":{"type":"number","x-mcp-header":"Size"}}}),
            json!({"properties":{"a":{"type":"string","x-mcp-header":"bad name"}}}),
            json!({"properties":{"a":{"items":field}}}),
            json!({"if":{"properties":{"a":field}}}),
            json!({"anyOf":[{"properties":{"a":field}}]}),
        ] {
            assert!(!mirrors.register(&json!({"name":"bad","inputSchema":schema})));
        }
        assert!(mirrors.register(&json!({"name":"good","inputSchema":{"type":"object"}})));
    }
}
