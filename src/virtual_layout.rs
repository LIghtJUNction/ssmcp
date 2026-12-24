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
#[cfg(test)]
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
