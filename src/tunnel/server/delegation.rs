//! Monotonic capability attenuation for cross-device / cross-agent delegation.
//!
//! Inspired by T3 Code Peer Link's immutable `linkOrigin`: whenever an agent
//! delegates work across `agent_inbox`, an immutable `DelegationScope` travels
//! with the message. Downstream hops can only inherit or further narrow the
//! scope—never widen path prefixes, re-enable writes, re-enable interpreters,
//! or extend expiration.

#![allow(dead_code)]

use serde::{Deserialize, Serialize};

pub(crate) const MAX_DELEGATION_DEPTH: usize = 8;
const MAX_PREFIXES: usize = 16;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DelegationRequest {
    #[serde(default)]
    pub(crate) allowed_prefixes: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) read_only: Option<bool>,
    #[serde(default)]
    pub(crate) allow_interpreter: Option<bool>,
    #[serde(default)]
    pub(crate) ttl_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DelegationScope {
    pub(crate) origin_agent: String,
    pub(crate) chain: Vec<String>,
    pub(crate) allowed_prefixes: Vec<String>,
    pub(crate) read_only: bool,
    pub(crate) allow_interpreter: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) expires_at: Option<u64>,
}

impl DelegationScope {
    /// Construct a root delegation scope initiated by `origin_agent`.
    pub(crate) fn root(
        origin_agent: &str,
        req: &DelegationRequest,
        now_unix: u64,
    ) -> Result<Self, &'static str> {
        let prefixes = match &req.allowed_prefixes {
            Some(list) => normalize_prefix_list(list)?,
            None => Vec::new(),
        };
        let expires_at = req.ttl_secs.map(|ttl| now_unix.saturating_add(ttl));
        Ok(Self {
            origin_agent: origin_agent.to_owned(),
            chain: vec![origin_agent.to_owned()],
            allowed_prefixes: prefixes,
            read_only: req.read_only.unwrap_or(true),
            allow_interpreter: req.allow_interpreter.unwrap_or(false),
            expires_at,
        })
    }

    /// Derive a strictly attenuated child scope for `next_hop`.
    /// Rejects any attempt to widen permissions, extend TTL, exceed max depth,
    /// or create a delegation cycle.
    pub(crate) fn attenuate(
        &self,
        next_hop: &str,
        req: Option<&DelegationRequest>,
        now_unix: u64,
    ) -> Result<Self, &'static str> {
        if let Some(exp) = self.expires_at
            && now_unix >= exp
        {
            return Err("parent delegation scope has expired");
        }
        if self.chain.len() >= MAX_DELEGATION_DEPTH {
            return Err("delegation chain depth limit reached");
        }
        if self.chain.iter().any(|hop| hop == next_hop) {
            return Err("delegation cycle detected");
        }

        let mut chain = self.chain.clone();
        chain.push(next_hop.to_owned());

        let Some(req) = req else {
            return Ok(Self {
                origin_agent: self.origin_agent.clone(),
                chain,
                allowed_prefixes: self.allowed_prefixes.clone(),
                read_only: self.read_only,
                allow_interpreter: self.allow_interpreter,
                expires_at: self.expires_at,
            });
        };

        // Monotonic read_only: once true, cannot become false.
        if self.read_only && req.read_only == Some(false) {
            return Err("cannot widen read_only delegation scope");
        }
        let read_only = self.read_only || req.read_only.unwrap_or(false);

        // Monotonic allow_interpreter: once false, cannot become true.
        if !self.allow_interpreter && req.allow_interpreter == Some(true) {
            return Err("cannot widen allow_interpreter delegation scope");
        }
        let allow_interpreter =
            self.allow_interpreter && req.allow_interpreter.unwrap_or(self.allow_interpreter);

        // Monotonic path prefixes: every requested prefix must be within at least
        // one parent prefix (if the parent constrained prefixes).
        let allowed_prefixes = match &req.allowed_prefixes {
            None => self.allowed_prefixes.clone(),
            Some(child_raw) => {
                let child = normalize_prefix_list(child_raw)?;
                if !self.allowed_prefixes.is_empty() {
                    if child.is_empty() {
                        return Err("cannot widen constrained allowed_prefixes to unbounded");
                    }
                    for prefix in &child {
                        if !self
                            .allowed_prefixes
                            .iter()
                            .any(|parent| is_subpath_of(prefix, parent))
                        {
                            return Err("cannot widen delegation allowed_prefixes");
                        }
                    }
                }
                child
            }
        };

        // Monotonic TTL: expiration can only move earlier, never later.
        let child_exp = req.ttl_secs.map(|ttl| now_unix.saturating_add(ttl));
        let expires_at = match (self.expires_at, child_exp) {
            (Some(p), Some(c)) => Some(p.min(c)),
            (Some(p), None) => Some(p),
            (None, Some(c)) => Some(c),
            (None, None) => None,
        };

        Ok(Self {
            origin_agent: self.origin_agent.clone(),
            chain,
            allowed_prefixes,
            read_only,
            allow_interpreter,
            expires_at,
        })
    }

    /// Enforce this capability scope against a concrete tool operation.
    pub(crate) fn check_operation(
        &self,
        target_path: Option<&str>,
        is_write: bool,
        uses_interpreter: bool,
        now_unix: u64,
    ) -> Result<(), &'static str> {
        if let Some(exp) = self.expires_at
            && now_unix >= exp
        {
            return Err("delegation scope has expired");
        }
        if is_write && self.read_only {
            return Err("operation denied by read_only delegation scope");
        }
        if uses_interpreter && !self.allow_interpreter {
            return Err("interpreter denied by delegation scope");
        }
        if !self.allowed_prefixes.is_empty() {
            let Some(raw_path) = target_path else {
                return Err("target path required under prefix-scoped delegation");
            };
            let path = normalize_virtual_path(raw_path)?;
            if !self
                .allowed_prefixes
                .iter()
                .any(|prefix| is_subpath_of(&path, prefix))
            {
                return Err("target path outside delegation allowed_prefixes");
            }
        }
        Ok(())
    }
}

fn normalize_prefix_list(raw: &[String]) -> Result<Vec<String>, &'static str> {
    if raw.len() > MAX_PREFIXES {
        return Err("too many delegation allowed_prefixes");
    }
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        out.push(normalize_virtual_path(item)?);
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn normalize_virtual_path(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('/') || trimmed.contains('\0') || trimmed.len() > 1024 {
        return Err("delegation path must be a valid absolute virtual path");
    }
    let mut segments = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            continue;
        }
        if seg == "." || seg == ".." {
            return Err("delegation path must not contain relative traversal");
        }
        segments.push(seg);
    }
    if segments.is_empty() {
        return Ok("/".to_owned());
    }
    Ok(format!("/{}", segments.join("/")))
}

fn is_subpath_of(child: &str, parent: &str) -> bool {
    if parent == "/" {
        return child.starts_with('/');
    }
    if child == parent {
        return true;
    }
    child
        .strip_prefix(parent)
        .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monotonic_attenuation_allows_narrowing_and_blocks_widening() {
        let now = 1_700_000_000;
        let root = DelegationScope::root(
            "ag-origin",
            &DelegationRequest {
                allowed_prefixes: Some(vec!["/_users/me/dev/project/".into()]),
                read_only: Some(true),
                allow_interpreter: Some(false),
                ttl_secs: Some(300),
            },
            now,
        )
        .unwrap();

        assert_eq!(root.allowed_prefixes, vec!["/_users/me/dev/project"]);
        assert!(root.read_only);
        assert!(!root.allow_interpreter);

        // Narrowing to a subdirectory and shorter TTL succeeds.
        let child = root
            .attenuate(
                "ag-worker",
                Some(&DelegationRequest {
                    allowed_prefixes: Some(vec!["/_users/me/dev/project/src".into()]),
                    read_only: Some(true),
                    allow_interpreter: Some(false),
                    ttl_secs: Some(60),
                }),
                now,
            )
            .unwrap();
        assert_eq!(child.origin_agent, "ag-origin");
        assert_eq!(child.chain, vec!["ag-origin", "ag-worker"]);
        assert_eq!(child.allowed_prefixes, vec!["/_users/me/dev/project/src"]);
        assert_eq!(child.expires_at, Some(now + 60));

        // Enforces read-only, interpreter ban, and exact path boundary (no prefix sibling bypass).
        assert!(
            child
                .check_operation(
                    Some("/_users/me/dev/project/src/main.rs"),
                    false,
                    false,
                    now
                )
                .is_ok()
        );
        assert!(
            child
                .check_operation(Some("/_users/me/dev/project/src/main.rs"), true, false, now)
                .is_err()
        );
        assert!(
            child
                .check_operation(Some("/_users/me/dev/project/src/main.rs"), false, true, now)
                .is_err()
        );
        assert!(
            child
                .check_operation(
                    Some("/_users/me/dev/project/src2/secret"),
                    false,
                    false,
                    now
                )
                .is_err()
        );

        // Widening read_only, allow_interpreter, or path prefix is rejected.
        assert!(
            child
                .attenuate(
                    "ag-sub",
                    Some(&DelegationRequest {
                        read_only: Some(false),
                        ..Default::default()
                    }),
                    now
                )
                .is_err()
        );
        assert!(
            child
                .attenuate(
                    "ag-sub",
                    Some(&DelegationRequest {
                        allow_interpreter: Some(true),
                        ..Default::default()
                    }),
                    now
                )
                .is_err()
        );
        assert!(
            child
                .attenuate(
                    "ag-sub",
                    Some(&DelegationRequest {
                        allowed_prefixes: Some(vec!["/_users/me/dev".into()]),
                        ..Default::default()
                    }),
                    now
                )
                .is_err()
        );
        // Delegation cycle is rejected.
        assert!(child.attenuate("ag-origin", None, now).is_err());
    }
}
