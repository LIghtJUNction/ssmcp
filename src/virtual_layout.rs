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

// Exact typed routes for the gated authenticated read-only projection.
// The full session layout remains unimplemented.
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
        PersonalHome(String),
        LegacyDeviceAlias(String),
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
            ["home", "me", ..] => Err(Error::NotFound),
            ["home", owner] if username(owner) => Ok(Destination::PersonalHome((*owner).into())),
            ["home", owner, host, rest @ ..] if username(owner) && device(host) => {
                join(&format!("/_users/{owner}/~{host}"), rest).map(Destination::LegacyDeviceAlias)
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
            Ok(Destination::LegacyDeviceAlias(
                "/_users/alice/~phone/report".into()
            ))
        );
        assert_eq!(
            resolve("/home/bob/phone/report"),
            Ok(Destination::LegacyDeviceAlias(
                "/_users/bob/~phone/report".into()
            ))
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

// Gated read-only protocol projection. The receiver's canonical dispatcher
// must authorize every operation before handing its result to this module.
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
        Read,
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
        encoding: Option<String>,
        offset: Option<u64>,
        limit: Option<usize>,
    }

    #[derive(Clone, Copy)]
    struct Range {
        offset: u64,
        limit: usize,
    }

    pub(crate) async fn bounded_operation<F: std::future::Future>(
        operation: F,
        budget: std::time::Duration,
    ) -> Result<F::Output, &'static str> {
        tokio::time::timeout(budget, operation)
            .await
            .map_err(|_| "virtual layout file read timed out")
    }

    enum Route {
        SyntheticRoot,
        PersonalHome(String),
        Canonical(String),
    }

    pub(crate) struct Read {
        op: Op,
        display: String,
        route: Route,
        range: Option<Range>,
    }

    impl Read {
        pub(crate) fn is_content(&self) -> bool {
            self.op == Op::Read
        }

        fn canonical_path(&self) -> Option<&str> {
            match &self.route {
                Route::Canonical(path) => Some(path),
                Route::SyntheticRoot | Route::PersonalHome(_) => None,
            }
        }

        pub(crate) fn personal_home_owner(&self) -> Option<&str> {
            match &self.route {
                Route::PersonalHome(owner) => Some(owner),
                _ => None,
            }
        }

        /// The receiver must resolve this exact owner and match the
        /// authenticated account before rendering. No automatic device mounts.
        pub(crate) fn empty_personal_home(&self) -> Option<Value> {
            self.personal_home_owner()?;
            let mut node =
                serde_json::json!({"path":self.display,"kind":"directory","mode":"0555"});
            if self.op == Op::Ls {
                node["entries"] = serde_json::json!([]);
            }
            Some(node)
        }

        pub(crate) fn synthetic_root(&self) -> Option<Value> {
            if !matches!(self.route, Route::SyntheticRoot) {
                return None;
            }
            let mut node = serde_json::json!({"path":"/","kind":"directory","mode":"0555"});
            if self.op == Op::Ls {
                node["entries"] = serde_json::json!([
                    {"name":"home","path":"/home","kind":"directory","mode":"0555"},
                    {"name":"mnt","path":"/mnt","kind":"directory","mode":"0555"}
                ]);
            }
            Some(node)
        }

        pub(crate) fn canonical_command(&self) -> Result<String, &'static str> {
            let path = self
                .canonical_path()
                .ok_or("synthetic root has no canonical command")?;
            let op = match self.op {
                Op::Ls => "ls",
                Op::Stat => "stat",
                Op::Read => "read",
            };
            let mut args = serde_json::json!({"path":path});
            if let Some(range) = self.range {
                args["encoding"] = serde_json::json!("base64");
                args["offset"] = serde_json::json!(range.offset);
                args["limit"] = serde_json::json!(range.limit);
            }
            Ok(format!("{op} {args}"))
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
        if input.schema != 2 || input.view != View::Fhs {
            return Err("unsupported layout request");
        }
        let canonical = match resolve(&input.path).map_err(|_| "invalid projection path")? {
            Destination::Canonical(canonical) | Destination::LegacyDeviceAlias(canonical) => {
                canonical
            }
            Destination::PersonalHome(owner)
                if input.op != Op::Read
                    && input.encoding.is_none()
                    && input.offset.is_none()
                    && input.limit.is_none() =>
            {
                return Ok(Read {
                    op: input.op,
                    display: input.path,
                    route: Route::PersonalHome(owner),
                    range: None,
                });
            }
            Destination::Root
                if input.op != Op::Read
                    && input.encoding.is_none()
                    && input.offset.is_none()
                    && input.limit.is_none() =>
            {
                return Ok(Read {
                    op: input.op,
                    display: input.path,
                    route: Route::SyntheticRoot,
                    range: None,
                });
            }
            _ => return Err("projection requires an ordinary authorized resource route"),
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
        let range = match input.op {
            Op::Read => {
                let tail = canonical
                    .strip_prefix("/_hosts/")
                    .and_then(|p| p.split_once('/').map(|(_, tail)| tail))
                    .or_else(|| {
                        canonical
                            .strip_prefix("/_users/")
                            .and_then(|p| p.split_once('/').map(|(_, rest)| rest))
                            .and_then(|rest| rest.strip_prefix('~'))
                            .and_then(|rest| rest.split_once('/').map(|(_, tail)| tail))
                    })
                    .filter(|tail| !tail.is_empty() && !tail.starts_with('_'))
                    .ok_or("file read requires an explicit ordinary device resource")?;
                let _ = tail;
                let (Some(offset), Some(limit)) = (input.offset, input.limit) else {
                    return Err("provide explicit offset and limit for layout file read");
                };
                if input.encoding.as_deref() != Some("base64")
                    || !(1..=crate::config::native::FILE_LIMIT).contains(&limit)
                    || offset.checked_add(limit as u64).is_none()
                {
                    return Err("invalid bounded layout file read");
                }
                Some(Range { offset, limit })
            }
            _ if input.encoding.is_some() || input.offset.is_some() || input.limit.is_some() => {
                return Err("range arguments require file read");
            }
            _ => None,
        };
        Ok(Read {
            op: input.op,
            display: input.path,
            route: Route::Canonical(canonical),
            range,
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
                return matches!(resolve(&path), Ok(Destination::PersonalHome(ref owner)) if owner == rest).then_some(path);
            };
            let device = tail.strip_prefix('~')?;
            format!("/home/{owner}/{device}")
        } else {
            return None;
        };
        matches!(resolve(&path), Ok(Destination::Canonical(ref value) | Destination::LegacyDeviceAlias(ref value)) if value == canonical)
            .then_some(path)
    }

    /// Rewrite an already authorized canonical result only if each name/path
    /// is an exact child and round-trips to the same resource. No metadata,
    /// mode, grant or native-path data is manufactured by the projector.
    pub(crate) fn project(read: &Read, mut result: Value) -> Result<Value, &'static str> {
        let canonical = read
            .canonical_path()
            .ok_or("synthetic root cannot project a canonical result")?;
        if result["path"] != canonical {
            return Err("canonical result path mismatch");
        }
        if let Some(range) = read.range {
            let encoded = result["base64"]
                .as_str()
                .ok_or("binary read result required")?;
            if encoded.len() > range.limit.div_ceil(3) * 4 {
                return Err("binary read exceeds requested bound");
            }
            let bytes = data_encoding::BASE64
                .decode(encoded.as_bytes())
                .map_err(|_| "invalid binary read result")?;
            let offset = result["offset"].as_u64().ok_or("read offset missing")?;
            let next = result["next_offset"]
                .as_u64()
                .ok_or("next offset missing")?;
            let size = result["size"].as_u64().ok_or("read size missing")?;
            let eof = result["eof"].as_bool().ok_or("read eof missing")?;
            if offset != range.offset
                || offset > size
                || bytes.len() > range.limit
                || offset.checked_add(bytes.len() as u64) != Some(next)
                || next > size
                || eof != (next == size)
                || bytes.len() as u64 != (size - offset).min(range.limit as u64)
            {
                return Err("invalid binary read receipt");
            }
            // Preserve the validated bytes and receipt; only the requested
            // display path changes. No unrelated response fields are copied.
            return Ok(serde_json::json!({
                "path":read.display,"base64":encoded,"offset":offset,
                "next_offset":next,"size":size,"eof":eof
            }));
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
            // Legacy me context is separate, not a registered personal mount.
            // Keep it accessible through the old namespace only.
            if canonical == "/_users" {
                entries.retain(|entry| !(entry["name"] == "me" && entry["path"] == "/_users/me"));
            }
            let mut seen = BTreeSet::new();
            for entry in entries {
                let name = entry["name"].as_str().ok_or("entry name required")?;
                let path = entry["path"].as_str().ok_or("entry path required")?;
                if !crate::config::native::valid_segment(name)
                    || path != format!("{}/{name}", canonical)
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
        let req = parse(r#"layout read {"schema":2,"view":"fhs","op":"ls","path":"/mnt/phone"}"#)
            .unwrap();
        assert_eq!(req.canonical_path(), Some("/_hosts/phone"));
        assert_eq!(
            parse(r#"layout read {"schema":2,"view":"fhs","op":"ls","path":"/mnt"}"#)
                .unwrap()
                .canonical_path(),
            Some("/_hosts")
        );
        for cmd in [
            r#"ls /mnt/phone"#,
            r#"layout read {"schema":2,"view":"fhs","op":"write","path":"/mnt/phone"}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"stat","path":"/etc/announcement"}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"stat","path":"/_admin/manage"}"#,
            r#"layout read {"schema":2,"schema":2,"view":"fhs","op":"ls","path":"/mnt"}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"ls","path":"/mnt","extra":"x"}"#,
            r#"layout read {"schema":1,"view":"fhs","op":"ls","path":"/mnt"}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"ls","path":"../mnt"}"#,
        ] {
            assert!(parse(cmd).is_err(), "{cmd}");
        }
    }

    #[test]
    fn personal_home_has_no_device_mirror_and_requires_receiver_owner_check() {
        let req = parse(r#"layout read {"schema":2,"view":"fhs","op":"ls","path":"/home/alice"}"#)
            .unwrap();
        assert_eq!(req.personal_home_owner(), Some("alice"));
        assert!(req.canonical_command().is_err());
        assert_eq!(
            req.empty_personal_home().unwrap()["entries"],
            serde_json::json!([])
        );
        assert!(parse(r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/home/alice","encoding":"base64","offset":0,"limit":1}"#).is_err());
        let req =
            parse(r#"layout read {"schema":2,"view":"fhs","op":"ls","path":"/home"}"#).unwrap();
        let listing = serde_json::json!({"path":"/_users","kind":"directory","entries":[
            {"name":"alice","path":"/_users/alice","kind":"directory","mode":"0555"},
            {"name":"me","path":"/_users/me","kind":"directory","mode":"0555"}
        ]});
        let out = project(&req, listing).unwrap();
        assert_eq!(out["entries"].as_array().unwrap().len(), 1);
        assert_eq!(out["entries"][0]["path"], "/home/alice");
        let req =
            parse(r#"layout read {"schema":2,"view":"fhs","op":"ls","path":"/home/alice/phone"}"#)
                .unwrap();
        let authorized = serde_json::json!({"path":"/_users/alice/~phone","kind":"directory","entries":[
            {"name":"docs","path":"/_users/alice/~phone/docs","kind":"directory","mode":"0500"}
        ]});
        let out = project(&req, authorized.clone()).unwrap();
        assert_eq!(out["entries"][0]["path"], "/home/alice/phone/docs");
        assert_eq!(out["entries"][0]["mode"], "0500");
        let mut wrong = authorized.clone();
        wrong["entries"][0]["path"] = serde_json::json!("/_users/bob/~phone/docs");
        assert!(project(&req, wrong).is_err());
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
            parse(r#"layout read {"schema":2,"view":"fhs","op":"ls","path":"/home/alice/phone"}"#)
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
            r#"layout read {"schema":2,"view":"fhs","op":"stat","path":"/mnt/phone/report"}"#,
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

    #[test]
    fn bounded_binary_read_maps_only_an_explicit_file_route() {
        let request = parse(r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/mnt/phone/docs/a%2Fb","encoding":"base64","offset":1,"limit":2}"#).unwrap();
        assert!(request.is_content());
        assert_eq!(
            request.canonical_command().unwrap(),
            r#"read {"encoding":"base64","limit":2,"offset":1,"path":"/_hosts/phone/docs/a%2Fb"}"#
        );
        for command in [
            r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/mnt/phone/docs/a","offset":0,"limit":1}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/mnt/phone/docs/a","encoding":"text","offset":0,"limit":1}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/mnt/phone/docs/a","encoding":"base64","offset":0,"limit":0}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/mnt/phone/docs/a","encoding":"base64","offset":0,"limit":262145}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/mnt/phone/docs/a","encoding":"base64","offset":18446744073709551615,"limit":1}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/mnt/phone","encoding":"base64","offset":0,"limit":1}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/home/alice/phone","encoding":"base64","offset":0,"limit":1}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/mnt/phone/_/secret","encoding":"base64","offset":0,"limit":1}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/etc/announcement","encoding":"base64","offset":0,"limit":1}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/_admin/manage","encoding":"base64","offset":0,"limit":1}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/mnt/phone/docs/a","encoding":"base64","offset":0,"limit":1,"limit":2}"#,
            r#"layout read {"schema":2,"view":"fhs","op":"ls","path":"/mnt/phone/docs","limit":2}"#,
        ] {
            assert!(parse(command).is_err(), "{command}");
        }
    }

    #[test]
    fn binary_read_receipt_is_bounded_and_exact() {
        let read = parse(r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/mnt/phone/file","encoding":"base64","offset":1,"limit":2}"#).unwrap();
        let receipt = serde_json::json!({
            "path":"/_hosts/phone/file","base64":"/4A=","offset":1,
            "next_offset":3,"size":5,"eof":false
        });
        let out = project(&read, receipt.clone()).unwrap();
        assert_eq!(out["path"], "/mnt/phone/file");
        assert_eq!(out["base64"], "/4A=");
        assert_eq!(out["next_offset"], 3);
        for (field, wrong) in [
            ("path", serde_json::json!("/_hosts/other/file")),
            ("base64", serde_json::json!("AAAAAA==")),
            ("base64", serde_json::json!("not b64")),
            ("offset", serde_json::json!(0)),
            ("next_offset", serde_json::json!(4)),
            ("size", serde_json::json!(2)),
            ("eof", serde_json::json!(true)),
        ] {
            let mut invalid = receipt.clone();
            invalid[field] = wrong;
            assert!(project(&read, invalid).is_err(), "{field}");
        }
        let empty = parse(r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/mnt/phone/file","encoding":"base64","offset":0,"limit":1}"#).unwrap();
        assert!(project(&empty, serde_json::json!({"path":"/_hosts/phone/file","base64":"","offset":0,"next_offset":0,"size":0,"eof":true})).is_ok());
    }

    #[tokio::test]
    async fn timeout_drops_the_delegated_future_without_replay() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        struct Guard(Arc<AtomicBool>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let guard = Guard(dropped.clone());
        let result = bounded_operation(
            async move {
                let _guard = guard;
                std::future::pending::<()>().await
            },
            std::time::Duration::from_millis(5),
        )
        .await;
        assert!(result.is_err());
        assert!(dropped.load(Ordering::SeqCst));
    }
    #[test]
    fn synthetic_projection_root_has_no_legacy_resource_route() {
        let root = parse(r#"layout read {"schema":2,"view":"fhs","op":"ls","path":"/"}"#).unwrap();
        assert!(root.canonical_command().is_err());
        let value = root.synthetic_root().unwrap();
        assert_eq!(value["path"], "/");
        assert_eq!(value["entries"].as_array().unwrap().len(), 2);
        assert_eq!(value["entries"][0]["name"], "home");
        assert_eq!(value["entries"][1]["name"], "mnt");
        assert!(parse(r#"layout read {"schema":2,"view":"fhs","op":"read","path":"/","encoding":"base64","offset":0,"limit":1}"#).is_err());
    }
}
