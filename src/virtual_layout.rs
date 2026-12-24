//! Common virtual-path projection primitives. Mapping a display path is not a
//! permission check; no operation is authorized by this module. Runtime view
//! activation remains disabled until the receiver integrates the canonical ACL.
use crate::config::{canonical_mount, valid_mount, valid_publisher_setting};

/// Used by the real offline config preview. Symbolic device names remain
/// symbolic and cannot be used to resolve a registered device route.
pub(crate) fn preview_device(device: &str, path: &str) -> Result<String, &'static str> {
    if !valid_publisher_setting(device) || !valid_mount(path) || canonical_mount(path) != path {
        return Err("invalid declared device target");
    }
    Ok(format!("/mnt/{device}{path}"))
}

// Runtime projection is deliberately not enabled yet. This contract defines
// exact typed routes for the future authenticated negotiation implementation.
mod candidate {
    const LIMIT: usize = 4096;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Error {
        Invalid,
        NotFound,
    }

    #[derive(Debug, PartialEq, Eq)]
    pub(super) enum Destination {
        Root,
        ServiceCatalog,
        Canonical(String),
        // Public and administrative resources require their own real dispatcher.
        Public(PublicNode),
        Administration(String),
    }

    #[derive(Debug, PartialEq, Eq)]
    pub(super) enum PublicNode {
        Home,
        Etc,
        Announcement,
        Usr,
        Tools,
        Tool(String),
    }

    fn username(name: &str) -> bool {
        matches!(name, "@demo" | "@guest")
            || (name.len() <= 64
                && name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b)))
    }

    fn device(name: &str) -> bool {
        name == "default" || crate::config::valid_publisher(name)
    }

    fn peer(name: &str) -> bool {
        name.len() <= 260
            && !name.contains('@')
            && !name
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\'))
            && name
                .parse::<axum::http::uri::Authority>()
                .is_ok_and(|a| a.as_str() == name && !a.host().is_empty())
    }

    fn join(prefix: &str, parts: &[&str]) -> Result<String, Error> {
        let path = if parts.is_empty() {
            prefix.to_owned()
        } else {
            format!("{prefix}/{}", parts.join("/"))
        };
        if path.len() > LIMIT {
            return Err(Error::Invalid);
        }
        Ok(path)
    }

    /// Receives an absolute, already normalized virtual path from the
    /// authenticated session. The namespace layer must never silently rebase
    /// an unsupported root on a publisher, or decode percent escapes.
    pub(super) fn resolve(path: &str) -> Result<Destination, Error> {
        if path == "/" {
            return Ok(Destination::Root);
        }
        if path.len() > LIMIT || !path.starts_with('/') {
            return Err(Error::Invalid);
        }
        let parts: Vec<_> = path[1..].split('/').collect();
        if parts.iter().enumerate().any(|(index, part)| {
            if index == 2 && parts.get(..2) == Some(&["srv", "shared"]) {
                !peer(part)
            } else {
                !crate::config::native::valid_segment(part)
            }
        }) {
            return Err(Error::Invalid);
        }
        let canonical =
            |prefix: &str, rest: &[&str]| join(prefix, rest).map(Destination::Canonical);
        match parts.as_slice() {
            ["home"] => canonical("/_users", &[]),
            ["home", "public"] => Ok(Destination::Public(PublicNode::Home)),
            ["home", "public", "announcement"] | ["etc", "announcement"] => {
                Ok(Destination::Public(PublicNode::Announcement))
            }
            ["home", "public", "tools"] | ["usr", "bin"] => {
                Ok(Destination::Public(PublicNode::Tools))
            }
            ["home", "public", "tools", name] | ["usr", "bin", name] if device(name) => {
                Ok(Destination::Public(PublicNode::Tool((*name).to_owned())))
            }
            ["home", "public", ..] => Err(Error::NotFound),
            ["home", owner] if username(owner) => canonical(&format!("/_users/{owner}"), &[]),
            ["home", owner, host, rest @ ..] if username(owner) && device(host) => {
                canonical(&format!("/_users/{owner}/~{host}"), rest)
            }
            ["mnt"] => canonical("/_hosts", &[]),
            ["mnt", host, rest @ ..] if device(host) => canonical(&format!("/_hosts/{host}"), rest),
            ["srv"] => Ok(Destination::ServiceCatalog),
            ["srv", "groups", rest @ ..] => canonical("/_teams", rest),
            ["srv", "shared", rest @ ..] => canonical("/_shared", rest),
            ["etc"] => Ok(Destination::Public(PublicNode::Etc)),
            ["usr"] => Ok(Destination::Public(PublicNode::Usr)),
            ["_admin", rest @ ..] => join("/_admin", rest).map(Destination::Administration),
            _ => Err(Error::NotFound),
        }
    }

    /// Only an explicit own-device path may be considered by existing
    /// root-shell transfer validation. All existing native file checks,
    /// authorization, same-file rejection and quotas still apply downstream.
    #[cfg(test)]
    pub(super) fn own_file_candidate(path: &str) -> Result<String, Error> {
        match resolve(path)? {
            Destination::Canonical(path)
                if path.strip_prefix("/_hosts/").is_some_and(|p| {
                    p.split_once('/').is_some_and(|(_, tail)| !tail.is_empty())
                }) =>
            {
                Ok(path)
            }
            _ => Err(Error::NotFound),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{candidate::*, *};

    #[test]
    fn preview_keeps_symbolic_registered_identity_and_legacy_keys() {
        assert_eq!(
            preview_device("device", "/home"),
            Ok("/mnt/device/home".to_owned())
        );
        assert_eq!(
            preview_device("${HOSTNAME}", "/"),
            Ok("/mnt/${HOSTNAME}/".to_owned())
        );
        assert!(preview_device("a/b", "/home").is_err());
        assert!(preview_device("device", "/home/..").is_err());
    }

    #[test]
    fn named_device_owners_have_distinct_canonical_routes() {
        assert_eq!(
            resolve("/mnt/phone/report"),
            Ok(Destination::Canonical("/_hosts/phone/report".into()))
        );
        assert_eq!(
            resolve("/home/alice/phone/report"),
            Ok(Destination::Canonical("/_users/alice/~phone/report".into()))
        );
        assert_eq!(
            resolve("/home/bob/phone/report"),
            Ok(Destination::Canonical("/_users/bob/~phone/report".into()))
        );
        assert_eq!(
            resolve("/srv/groups/team"),
            Ok(Destination::Canonical("/_teams/team".into()))
        );
        assert_eq!(
            resolve("/srv/shared/peer.example:8443/id"),
            Ok(Destination::Canonical(
                "/_shared/peer.example:8443/id".into()
            ))
        );
    }

    #[test]
    fn special_nodes_never_become_ordinary_device_paths() {
        for path in [
            "/proc",
            "/sys",
            "/dev",
            "/root",
            "/etc/passwd",
            "/home/public/private",
            "/mnt/${HOSTNAME}/docs",
        ] {
            assert!(resolve(path).is_err(), "{path}");
        }
        assert_eq!(
            resolve("/etc/announcement"),
            Ok(Destination::Public(PublicNode::Announcement))
        );
        assert_eq!(
            resolve("/home/public/tools/health"),
            Ok(Destination::Public(PublicNode::Tool("health".into())))
        );
        assert_eq!(
            resolve("/_admin/manage"),
            Ok(Destination::Administration("/_admin/manage".into()))
        );
    }

    #[test]
    fn own_transfer_requires_specific_device_file_and_preserves_names() {
        assert_eq!(
            own_file_candidate("/mnt/phone/files/猫 猫"),
            Ok("/_hosts/phone/files/猫 猫".into())
        );
        assert_eq!(
            own_file_candidate("/mnt/phone/files/a%2Fb"),
            Ok("/_hosts/phone/files/a%2Fb".into())
        );
        for path in [
            "/mnt",
            "/mnt/phone",
            "/home/alice/phone/file",
            "/srv/shared/peer.example/id",
            "/etc/announcement",
            "/_admin/manage",
            "/mnt/phone/files/../secret",
            "/mnt/phone/files//x",
            "/mnt/phone/files/a\\b",
        ] {
            assert!(own_file_candidate(path).is_err(), "{path}");
        }
    }
}

// Read-only protocol preparation. Not part of the server dispatch, and never
// processes a real resource result until the feature-specific ACL review.
pub(crate) mod read_contract {
    use super::candidate::{Destination, resolve};
    use serde::Deserialize;
    use serde_json::Value;
    use std::collections::BTreeSet;

    #[derive(Debug, Deserialize, PartialEq, Eq)]
    #[serde(rename_all = "lowercase")]
    enum Op {
        Ls,
        Stat,
    }

    #[derive(Debug, Deserialize, PartialEq, Eq)]
    #[serde(rename_all = "lowercase")]
    enum View {
        Fhs,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        schema: u32,
        view: View,
        op: Op,
        path: String,
    }

    pub(crate) struct Read {
        op: Op,
        display: String,
        canonical: String,
    }

    impl Read {
        pub(crate) fn canonical_command(&self) -> String {
            let op = match self.op {
                Op::Ls => "ls",
                Op::Stat => "stat",
            };
            format!("{op} {}", serde_json::json!({"path":self.canonical}))
        }
    }

    /// Only this explicit new verb envelope may request the preview subset.
    /// Merely adding a tool argument is unsafe on older servers that ignore it.
    pub(crate) fn parse(command: &str) -> Result<Read, &'static str> {
        let json = command
            .strip_prefix("layout read ")
            .ok_or("read-only layout envelope required")?;
        if json.len() > 8192 {
            return Err("layout request too large");
        }
        let input: Request =
            serde_json::from_str(json).map_err(|_| "invalid layout read request")?;
        if input.schema != 1 || input.view != View::Fhs {
            return Err("unsupported layout request");
        }
        let Destination::Canonical(canonical) =
            resolve(&input.path).map_err(|_| "invalid projection path")?
        else {
            return Err("projection requires an ordinary authorized resource route");
        };
        // The first actual read-only adapter should cover own devices and
        // existing user projections; other namespace contracts stay separate.
        if !(canonical == "/_hosts"
            || canonical.starts_with("/_hosts/")
            || canonical == "/_users"
            || canonical.starts_with("/_users/"))
        {
            return Err("unsupported read-only projection");
        }
        Ok(Read {
            op: input.op,
            display: input.path,
            canonical,
        })
    }

    fn display_for(canonical: &str) -> Option<String> {
        let path = if canonical == "/_hosts" {
            "/mnt".to_owned()
        } else if let Some(rest) = canonical.strip_prefix("/_hosts/") {
            format!("/mnt/{rest}")
        } else if canonical == "/_users" {
            "/home".to_owned()
        } else if let Some(rest) = canonical.strip_prefix("/_users/") {
            let Some((owner, tail)) = rest.split_once('/') else {
                let path = format!("/home/{rest}");
                return matches!(resolve(&path), Ok(Destination::Canonical(ref value)) if value == canonical).then_some(path);
            };
            let device = tail.strip_prefix('~')?;
            format!("/home/{owner}/{device}")
        } else {
            return None;
        };
        matches!(resolve(&path), Ok(Destination::Canonical(ref value)) if value == canonical)
            .then_some(path)
    }

    /// Rewrite an already authorized canonical result only if each name/path
    /// is an exact child and round-trips to the same resource. No metadata,
    /// mode, grant or native-path data is manufactured by the projector.
    pub(crate) fn project(read: &Read, mut result: Value) -> Result<Value, &'static str> {
        if result["path"] != read.canonical {
            return Err("canonical result path mismatch");
        }
        if !matches!(result["kind"].as_str(), Some("file" | "directory")) {
            return Err("invalid result resource kind");
        }
        if read.op == Op::Ls {
            if result["kind"] != "directory" {
                return Err("listing result must be a directory");
            }
            let entries = result["entries"]
                .as_array_mut()
                .ok_or("listing entries required")?;
            if entries.len() > 4096 {
                return Err("listing exceeds entry limit");
            }
            let mut seen = BTreeSet::new();
            for entry in entries {
                let name = entry["name"].as_str().ok_or("entry name required")?;
                let path = entry["path"].as_str().ok_or("entry path required")?;
                if !crate::config::native::valid_segment(name)
                    || path != format!("{}/{name}", read.canonical)
                {
                    return Err("entry is not an exact canonical child");
                }
                let display = display_for(path).ok_or("entry is not in this projection")?;
                let rest = display
                    .strip_prefix(&format!("{}/", read.display))
                    .filter(|rest| !rest.is_empty() && !rest.contains('/'))
                    .ok_or("entry is not an exact display child")?;
                if !seen.insert(rest.to_owned()) {
                    return Err("duplicate projected entry");
                }
                entry["name"] = Value::String(rest.to_owned());
                entry["path"] = Value::String(display);
            }
        }
        result["path"] = Value::String(read.display.clone());
        Ok(result)
    }

    #[test]
    fn envelope_accepts_only_explicit_readonly_projection() {
        let req = parse(r#"layout read {"schema":1,"view":"fhs","op":"ls","path":"/mnt/phone"}"#)
            .unwrap();
        assert_eq!(req.canonical, "/_hosts/phone");
        assert_eq!(
            parse(r#"layout read {"schema":1,"view":"fhs","op":"ls","path":"/mnt"}"#)
                .unwrap()
                .canonical,
            "/_hosts"
        );
        for cmd in [
            r#"ls /mnt/phone"#,
            r#"layout read {"schema":1,"view":"fhs","op":"write","path":"/mnt/phone"}"#,
            r#"layout read {"schema":1,"view":"fhs","op":"stat","path":"/etc/announcement"}"#,
            r#"layout read {"schema":1,"view":"fhs","op":"stat","path":"/_admin/manage"}"#,
            r#"layout read {"schema":1,"schema":1,"view":"fhs","op":"ls","path":"/mnt"}"#,
            r#"layout read {"schema":1,"view":"fhs","op":"ls","path":"/mnt","extra":"x"}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"ls","path":"/mnt"}"#,
            r#"layout read {"schema":1,"view":"fhs","op":"ls","path":"../mnt"}"#,
        ] {
            assert!(parse(cmd).is_err(), "{cmd}");
        }
    }

    #[test]
    fn listing_preserves_acl_projection_and_rejects_unrelated_paths() {
        let req = parse(r#"layout read {"schema":1,"view":"fhs","op":"ls","path":"/home/alice"}"#)
            .unwrap();
        let authorized = serde_json::json!({"path":"/_users/alice","kind":"directory","entries":[
            {"name":"~phone","path":"/_users/alice/~phone","kind":"directory","mode":"0500"}
        ]});
        let out = project(&req, authorized.clone()).unwrap();
        assert_eq!(out["path"], "/home/alice");
        assert_eq!(out["entries"][0]["name"], "phone");
        assert_eq!(out["entries"][0]["path"], "/home/alice/phone");
        assert_eq!(out["entries"][0]["mode"], "0500");
        for path in [
            "/_users/bob/~phone",
            "/_users/alice/phone",
            "/_users/alice/~phone/secret",
        ] {
            let mut wrong = authorized.clone();
            wrong["entries"][0]["path"] = serde_json::json!(path);
            assert!(project(&req, wrong).is_err(), "{path}");
        }
        let mut duplicate = authorized.clone();
        duplicate["entries"]
            .as_array_mut()
            .unwrap()
            .push(authorized["entries"][0].clone());
        assert!(project(&req, duplicate).is_err());
    }

    #[test]
    fn native_literal_tilde_and_percent_names_are_not_reinterpreted() {
        let req =
            parse(r#"layout read {"schema":1,"view":"fhs","op":"ls","path":"/home/alice/phone"}"#)
                .unwrap();
        let out = project(&req, serde_json::json!({"path":"/_users/alice/~phone","kind":"directory","entries":[
            {"name":"~literal","path":"/_users/alice/~phone/~literal","kind":"file","mode":"0400"},
            {"name":"a%2Fb","path":"/_users/alice/~phone/a%2Fb","kind":"file","mode":"0000"}
        ]})).unwrap();
        assert_eq!(out["entries"][0]["path"], "/home/alice/phone/~literal");
        assert_eq!(out["entries"][1]["path"], "/home/alice/phone/a%2Fb");
        assert_eq!(out["entries"][1]["mode"], "0000");
    }

    #[test]
    fn stat_keeps_mode_and_reports_only_exact_expected_path() {
        let req = parse(
            r#"layout read {"schema":1,"view":"fhs","op":"stat","path":"/mnt/phone/report"}"#,
        )
        .unwrap();
        let value =
            serde_json::json!({"path":"/_hosts/phone/report","kind":"file","mode":"0400","size":5});
        let out = project(&req, value).unwrap();
        assert_eq!(
            out,
            serde_json::json!({"path":"/mnt/phone/report","kind":"file","mode":"0400","size":5})
        );
    }
}
