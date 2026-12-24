//! Versioned read-only namespace capability contract. Never resolves a path,
//! changes a session root, opens a host file or grants access.
use serde::{Deserialize, Serialize};

const SCHEMA: u32 = 1;
const MAX_QUERY: usize = 1024;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum View {
    Legacy,
    Fhs,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    schema: u32,
    view: View,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct Contract {
    schema: u32,
    active: View,
    supported: [View; 1],
    preview_only: [View; 1],
}

/// Discovery (empty input) or explicit read-only compatibility check.
///
/// The receiver must not advertise FHS as supported until every operation
/// goes through the same canonical authorization resolver. No query here
/// activates a view and FHS fails closed rather than switching to legacy.
pub(super) fn check(query: &str) -> Result<Contract, &'static str> {
    if query.len() > MAX_QUERY {
        return Err("layout query exceeds the size limit");
    }
    if !query.is_empty() {
        let request: Query = serde_json::from_str(query).map_err(|_| "invalid layout query")?;
        if request.schema != SCHEMA {
            return Err("unsupported layout schema");
        }
        if request.view != View::Legacy {
            return Err("requested layout is not enabled");
        }
    }
    Ok(Contract {
        schema: SCHEMA,
        active: View::Legacy,
        supported: [View::Legacy],
        preview_only: [View::Fhs],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_and_explicit_legacy_are_equal() {
        let discover = check("").unwrap();
        assert_eq!(check(r#"{"schema":1,"view":"legacy"}"#), Ok(discover));
        assert_eq!(
            serde_json::to_value(check("").unwrap()).unwrap(),
            serde_json::json!({
                "schema": 1,
                "active": "legacy",
                "supported": ["legacy"],
                "preview_only": ["fhs"]
            })
        );
    }

    #[test]
    fn fhs_is_preview_only_and_does_not_fall_back() {
        assert_eq!(
            check(r#"{"schema":1,"view":"fhs"}"#),
            Err("requested layout is not enabled")
        );
        assert_eq!(check("").unwrap().active, View::Legacy);
    }

    #[test]
    fn malformed_unknown_duplicate_and_oversized_queries_fail_closed() {
        for query in [
            r#"{"schema":2,"view":"legacy"}"#,
            r#"{"schema":1,"view":"future"}"#,
            r#"{"schema":1,"view":"legacy","extra":true}"#,
            r#"{"schema":1,"schema":1,"view":"legacy"}"#,
            r#"{"view":"legacy"}"#,
            "{}",
            "null",
        ] {
            assert!(check(query).is_err(), "{query}");
        }
        assert!(check(&" ".repeat(MAX_QUERY + 1)).is_err());
    }
}
