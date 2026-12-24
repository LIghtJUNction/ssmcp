//! Pure layout migration preview. This is deliberately not used to open a
//! local path, register a mount, grant access, or change configuration.
use super::{HOSTNAME_PUBLISHER, canonical_mount, reserved_mount, valid_mount, valid_publisher};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Layout {
    Legacy,
    Fhs,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientLayout {
    schema: u32,
    layout: Layout,
}

impl ClientLayout {
    fn parse(text: &str) -> Result<Self, &'static str> {
        let config: Self = toml::from_str(text).map_err(|_| "invalid client layout")?;
        if config.schema != 1 {
            return Err("unsupported client layout schema");
        }
        Ok(config)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum MountTarget {
    DevicePath(String),
    /// Subject-bound alias declaration only. It has no canonical path until
    /// the authenticated server creates an authorized owner-bound record.
    PendingHomeAlias(String),
}

fn device_path(path: &str) -> Result<String, &'static str> {
    let canonical = canonical_mount(path);
    if !valid_mount(canonical) || reserved_mount(canonical) {
        return Err("invalid device target");
    }
    Ok(canonical.to_owned())
}

/// The caller must provide the already-resolved local registered device
/// identity, never a value from an untrusted route or process environment.
/// This function only parses the representation; it cannot authorize it.
fn parse_target(
    layout: Layout,
    target: &str,
    registered_device: &str,
) -> Result<MountTarget, &'static str> {
    if layout == Layout::Legacy {
        return device_path(target).map(MountTarget::DevicePath);
    }
    if !valid_publisher(registered_device) {
        return Err("invalid registered device");
    }
    if let Some(relative) = target.strip_prefix("~/") {
        if relative.is_empty() {
            return Err("home root is reserved");
        }
        let path = format!("/{relative}");
        if !valid_mount(&path) || reserved_mount(&path) {
            return Err("invalid home alias");
        }
        return Ok(MountTarget::PendingHomeAlias(path));
    }
    let rest = target
        .strip_prefix("/mnt/")
        .ok_or("expected /mnt/device/target or ~/alias")?;
    let (device, relative) = rest.split_once('/').ok_or("missing device target")?;
    if device != HOSTNAME_PUBLISHER && device != registered_device {
        return Err("target device does not match local registration");
    }
    device_path(&format!("/{relative}")).map(MountTarget::DevicePath)
}

/// Preview existing device-relative mount keys without moving source paths,
/// changing access grants or creating home aliases.
fn preview_legacy(
    device: &str,
    paths: impl IntoIterator<Item = impl AsRef<str>>,
) -> Result<Vec<(String, String)>, &'static str> {
    if !valid_publisher(device) {
        return Err("invalid registered device");
    }
    let mut seen = BTreeSet::new();
    paths
        .into_iter()
        .map(|path| {
            let path = device_path(path.as_ref())?;
            if !seen.insert(path.clone()) {
                return Err("duplicate canonical target");
            }
            let display = if path == "/" {
                format!("/mnt/{device}/")
            } else {
                format!("/mnt/{device}{path}")
            };
            Ok((path, display))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_version_and_unknown_fields_fail_closed() {
        assert_eq!(
            ClientLayout::parse("schema=1\nlayout='fhs'"),
            Ok(ClientLayout {
                schema: 1,
                layout: Layout::Fhs
            })
        );
        for config in [
            "schema=2\nlayout='fhs'",
            "schema=1\nlayout='fhs'\nextra=true",
            "layout='fhs'",
            "schema=1\nlayout='unknown'",
        ] {
            assert!(ClientLayout::parse(config).is_err());
        }
        // Existing configuration rejects new keys: keep the sidecar separate.
        assert!(toml::from_str::<crate::config::Config>("layout='fhs'").is_err());
    }

    #[test]
    fn unchanged_legacy_native_mount_names() {
        for path in [
            "/",
            "/home",
            "/mnt/dev/files",
            "/usr/bin",
            "/etc",
            "/~literal",
        ] {
            assert_eq!(
                parse_target(Layout::Legacy, path, "dev"),
                Ok(MountTarget::DevicePath(path.to_owned()))
            );
        }
        assert!(parse_target(Layout::Legacy, "~/documents", "dev").is_err());
    }

    #[test]
    fn only_registered_device_and_existing_placeholder_are_accepted() {
        for target in ["/mnt/dev/home", "/mnt/${HOSTNAME}/home"] {
            assert_eq!(
                parse_target(Layout::Fhs, target, "dev"),
                Ok(MountTarget::DevicePath("/home".to_owned()))
            );
        }
        for target in [
            "/mnt/other/home",
            "/mnt/${DEVICE}/home",
            "/mnt/dev/../home",
            "/mnt/dev//home",
            "/mnt/dev/_users/alice",
            "/mnt/dev",
            "/home",
        ] {
            assert!(
                parse_target(Layout::Fhs, target, "dev").is_err(),
                "{target}"
            );
        }
        assert!(parse_target(Layout::Fhs, "/mnt/${HOSTNAME}/home", "${HOSTNAME}").is_err());
    }

    #[test]
    fn home_intent_never_resolves_to_device_or_host_home() {
        assert_eq!(
            parse_target(Layout::Fhs, "~/documents", "dev"),
            Ok(MountTarget::PendingHomeAlias("/documents".to_owned()))
        );
        for target in [
            "~/",
            "~/../documents",
            "~//documents",
            "~other/documents",
            "~/_users/x",
        ] {
            assert!(
                parse_target(Layout::Fhs, target, "dev").is_err(),
                "{target}"
            );
        }
    }

    #[test]
    fn preview_keeps_canonical_keys_and_detects_duplicates() {
        let pairs = preview_legacy("dev", ["/", "/mnt/native", "/home", "/etc"]).unwrap();
        for (canonical, display) in pairs {
            assert_eq!(
                parse_target(Layout::Fhs, &display, "dev"),
                Ok(MountTarget::DevicePath(canonical))
            );
        }
        assert!(preview_legacy("dev", ["/home", "/home/"]).is_err());
        assert!(preview_legacy("dev", ["/_users/foo"]).is_err());
    }
}
