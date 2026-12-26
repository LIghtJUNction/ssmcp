//! Pure name, destination, mount-path, and loopback upstream validators for SSMCP configuration.
use axum::http::Uri;
use std::net::Ipv6Addr;

pub(crate) fn valid_name(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// A literal placeholder in publisher configuration, resolved only on the publishing device.
pub(crate) const HOSTNAME_PUBLISHER: &str = "${HOSTNAME}";

pub(crate) fn valid_publisher_setting(name: &str) -> bool {
    name == HOSTNAME_PUBLISHER || (!name.starts_with('_') && valid_publisher(name))
}

/// Normalize the minimal `prefix` field (e.g. `"/phk110"`, `"phk110"`, or `"${HOSTNAME}"`).
pub(crate) fn normalize_prefix(raw: &str) -> crate::Result<String> {
    let trimmed = raw.strip_prefix('/').unwrap_or(raw);
    if valid_publisher_setting(trimmed) {
        Ok(trimmed.to_owned())
    } else {
        Err("invalid prefix; use a single name (with optional leading '/'), at most 64 ASCII letters, digits, dots, underscores, or hyphens, or ${HOSTNAME}".into())
    }
}

pub(crate) fn valid_publisher(name: &str) -> bool {
    (!name.starts_with('_') || name.starts_with("_auto-"))
        && name.len() <= 64
        && name != "default"
        && valid_name(name)
}

pub(super) const fn https_port() -> u16 {
    443
}

pub(crate) fn valid_host(host: &str) -> bool {
    let ipv6 = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .is_some_and(|host| host.parse::<Ipv6Addr>().is_ok());
    valid_name(host) || ipv6
}

pub(crate) fn split_destination(destination: &str) -> Option<(Option<&str>, &str)> {
    if let Some((username, host)) = destination.split_once('@') {
        return (valid_name(username) && valid_host(host)).then_some((Some(username), host));
    }
    let looks_like_host =
        destination.contains('.') || destination == "localhost" || destination.starts_with('[');
    (looks_like_host && valid_host(destination)).then_some((None, destination))
}

pub(crate) fn valid_destination(destination: &str) -> bool {
    split_destination(destination).is_some()
}

pub(crate) fn valid_mount(path: &str) -> bool {
    path == "/"
        || path
            .strip_prefix('/')
            .is_some_and(|path| path.split('/').all(valid_mount_segment))
}

fn valid_mount_segment(segment: &str) -> bool {
    !matches!(segment, "" | "." | "..")
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._~-!$".contains(&byte))
}

pub(crate) fn canonical_mount(path: &str) -> &str {
    path.strip_suffix('/')
        .filter(|base| base.len() > 1)
        .unwrap_or(path)
}

/// Any top-level path starting with `/_` is reserved for server-side mounts.
pub(crate) fn reserved_mount(path: &str) -> bool {
    path.strip_prefix('/')
        .is_some_and(|rest| rest.starts_with('_'))
}

pub(super) fn valid_upstream(uri: &Uri) -> bool {
    let loopback = uri.authority().is_some_and(|authority| {
        !authority.as_str().contains('@')
            && matches!(authority.host(), "127.0.0.1" | "[::1]")
            && (authority.as_str() == authority.host()
                || authority.port_u16().is_some_and(|port| port != 0))
    });
    uri.scheme_str() == Some("http") && loopback && uri.query().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_names_destinations_and_reserved_mounts() {
        assert!(valid_publisher_setting(HOSTNAME_PUBLISHER));
        assert!(!valid_publisher("default"));
        assert!(!valid_publisher("_reserved"));
        assert!(valid_destination("alice@[::1]"));
        assert!(valid_destination("alice@relay.example.com"));
        assert!(valid_destination("relay.example.com"));
        assert!(valid_destination("localhost"));
        assert!(valid_destination("[::1]"));
        assert!(!valid_destination("alice"));
        assert_eq!(
            split_destination("relay.example.com"),
            Some((None, "relay.example.com"))
        );
        assert_eq!(
            split_destination("alice@relay.example.com"),
            Some((Some("alice"), "relay.example.com"))
        );
        assert!(reserved_mount("/_hosts"));
        assert!(reserved_mount("/_users/alice"));
        assert!(reserved_mount("/_custom"));
        assert!(!reserved_mount("/notes"));
        assert!(!reserved_mount("/notes/_child"));
        assert_eq!(canonical_mount("/notes/"), "/notes");
        assert_eq!(canonical_mount("/"), "/");
    }

    #[test]
    fn valid_upstream_allows_only_loopback_http_without_query() {
        assert!(valid_upstream(
            &"http://127.0.0.1:7330/mcp".parse().unwrap()
        ));
        assert!(valid_upstream(&"http://[::1]:8080/mcp".parse().unwrap()));
        assert!(!valid_upstream(
            &"https://127.0.0.1:7330/mcp".parse().unwrap()
        ));
        assert!(!valid_upstream(
            &"http://127.0.0.1:7330/mcp?x=1".parse().unwrap()
        ));
        assert!(!valid_upstream(&"http://example.com/mcp".parse().unwrap()));
    }
}
