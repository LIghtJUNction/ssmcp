//! Pure layout migration preview. This is deliberately not used to open a
//! local path, register a mount, grant access, or change configuration.
use super::{
    HOSTNAME_PUBLISHER, canonical_mount, reserved_mount, valid_mount, valid_publisher_setting,
};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read},
    path::Path,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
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
    #[serde(default)]
    aliases: Vec<AliasDeclaration>,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct AliasDeclaration {
    target: String,
    source: String,
}

impl ClientLayout {
    fn parse(text: &str) -> Result<Self, &'static str> {
        let config: Self = toml::from_str(text).map_err(|_| "invalid client layout")?;
        if !matches!(config.schema, 1 | 2) {
            return Err("unsupported client layout schema");
        }
        if (config.schema == 1 || config.layout != Layout::Fhs) && !config.aliases.is_empty() {
            return Err("home aliases require FHS sidecar schema 2");
        }
        if config.aliases.len() > 128 {
            return Err("too many home alias declarations");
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
    if !valid_publisher_setting(registered_device) {
        return Err("invalid registered device");
    }
    if let Some(relative) = target.strip_prefix("~/") {
        if relative.is_empty() {
            return Err("home root is reserved");
        }
        let path = format!("/{relative}");
        if !valid_mount(&path) || reserved_mount(&path) || relative.starts_with('_') {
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
    if !valid_publisher_setting(device) {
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
            let display = crate::virtual_layout::preview_device(device, &path)?;
            Ok((path, display))
        })
        .collect()
}

const SIDECAR_LIMIT: u64 = 16 * 1024;

/// Same regular-file/no-follow/nonblocking pattern as the existing plugin
/// manifest reader, with a smaller independent limit and no content in errors.
fn sidecar_layout(path: &Path) -> crate::Result<(ClientLayout, Option<String>)> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((
                ClientLayout {
                    schema: 1,
                    layout: Layout::Legacy,
                    aliases: vec![],
                },
                None,
            ));
        }
        Err(_) => return Err("cannot inspect client layout sidecar".into()),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > SIDECAR_LIMIT {
        return Err("client layout sidecar must be a regular file no larger than 16 KiB".into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT, never follow a raced symlink.
        options.custom_flags(0x0020_0000);
    }
    let file = options
        .open(path)
        .map_err(|_| "cannot open client layout sidecar")?;
    let metadata = file
        .metadata()
        .map_err(|_| "cannot inspect client layout sidecar")?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > SIDECAR_LIMIT {
        return Err("client layout sidecar must be a regular file no larger than 16 KiB".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT: reject non-symlink reparse points too.
        if metadata.file_attributes() & 0x0400 != 0 {
            return Err("client layout sidecar must not be a reparse point".into());
        }
    }
    let mut text = String::new();
    file.take(SIDECAR_LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|_| "cannot read client layout sidecar")?;
    if text.len() as u64 > SIDECAR_LIMIT {
        return Err("client layout sidecar exceeds 16 KiB".into());
    }
    Ok((ClientLayout::parse(&text)?, Some(text)))
}

/// Inspect the effective declared configuration snapshot only. No imports are
/// loaded, credentials read, identity resolved or publisher contacted.
pub(super) fn check(
    path: &Path,
    config: &super::Config,
    target: &str,
) -> crate::Result<serde_json::Value> {
    Ok(plan(path, config, target)?.0)
}

fn plan(
    path: &Path,
    config: &super::Config,
    target: &str,
) -> crate::Result<(serde_json::Value, Option<String>)> {
    let sidecar = path.with_file_name("client-layout.toml");
    if sidecar == path {
        return Err("selected configuration collides with layout sidecar name".into());
    }
    let (settings, sidecar_text) = sidecar_layout(&sidecar)?;
    let (_, host) = config
        .host(target)
        .map_err(|_| "unknown configured target")?;
    let name = host
        .publisher_name
        .as_deref()
        .ok_or("publisher name is not configured; preview requires a stable name or ${HOSTNAME}")?;
    let paths = config.mounts.keys().chain(host.mounts.keys());
    let pairs = preview_legacy(name, paths)?;
    let declared: BTreeSet<_> = pairs.iter().map(|(path, _)| path.clone()).collect();
    let rows = pairs.into_iter().map(|(canonical, virtual_path)| {
        serde_json::json!({"device_target": canonical,"virtual_target": virtual_path})
    }).collect::<Vec<_>>();
    let mut aliases = BTreeSet::<String>::new();
    let mut intentions = Vec::new();
    for declaration in settings.aliases {
        let MountTarget::PendingHomeAlias(alias) =
            parse_target(Layout::Fhs, &declaration.target, name)?
        else {
            return Err("alias target must be a literal ~/ path".into());
        };
        let MountTarget::DevicePath(source) = parse_target(Layout::Fhs, &declaration.source, name)?
        else {
            return Err("alias source must be the configured device target".into());
        };
        if source
            .strip_prefix('/')
            .is_some_and(|part| part.starts_with('_'))
            || !declared.contains(&source)
        {
            return Err("alias source is not an existing declared device mount".into());
        }
        if aliases.iter().any(|previous| {
            previous == &alias
                || previous.starts_with(&format!("{alias}/"))
                || alias.starts_with(&format!("{previous}/"))
        }) {
            return Err("duplicate or overlapping home alias declaration".into());
        }
        aliases.insert(alias.clone());
        intentions.push(serde_json::json!({
            "target":format!("~{alias}"), "device_target":source,
            "status":"pending_owner_binding"
        }));
    }
    let mut receipt = serde_json::json!({
        "schema": settings.schema,
        "layout_preference": settings.layout,
        "publisher_identity": if name == HOSTNAME_PUBLISHER { "symbolic" } else { "configured" },
        "runtime_layout_enabled": false,
        "declared_mounts": rows,
        "imports_not_expanded": config.imports.len(),
    });
    if settings.schema == 2 {
        receipt["personal_aliases"] = serde_json::json!(intentions);
        receipt["alias_registry"] = serde_json::json!("not_bound");
    }
    Ok((receipt, sidecar_text))
}

/// Preview only ordinary direct native declarations, not live file types or
/// registered identity. Names remain separate from the canonical routes.
fn prefix_preview(
    prefix: &str,
    config: &super::Config,
    host: &super::Host,
) -> crate::Result<serde_json::Value> {
    let root = prefix
        .strip_prefix('/')
        .and_then(|rest| rest.split('/').next());
    if prefix == "/"
        || prefix.len() > 256
        || !valid_mount(prefix)
        || reserved_mount(prefix)
        || crate::proxy::is_guide_path(prefix)
        || prefix.contains(['~', '$'])
        || root.is_none_or(|name| name.starts_with('_') || matches!(name, "home" | "mnt" | "srv"))
    {
        return Err("invalid or reserved display prefix".into());
    }
    let mut paths = BTreeSet::new();
    let mut candidates = Vec::new();
    let mut skipped = 0;
    for (key, declaration) in config.mounts.iter().chain(host.mounts.iter()) {
        let path = device_path(key)?;
        if !paths.insert(path.clone()) || paths.len() > 512 {
            return Err(
                "duplicate canonical target or too many declared mounts for prefix preview".into(),
            );
        }
        let spec = declaration.get_ref();
        if path != "/"
            && !spec.resource().trim().is_empty()
            && !spec.resource().starts_with("resource:")
            && spec.temporary().is_none()
        {
            let proposed = format!("{prefix}{path}");
            if proposed.len() > 4096 {
                return Err("proposed display path too long".into());
            }
            candidates
                .push(serde_json::json!({"device_target":path,"proposed_display_path":proposed}));
        } else {
            skipped += 1;
        }
    }
    // Check all declared paths, including skipped mount kinds, so a native
    // parent never implies ownership of a distinct nested declaration.
    for path in &paths {
        if path == "/" && paths.len() > 1 {
            return Err(
                "overlapping canonical targets; prefix preview requires separate mounts".into(),
            );
        }
        let child = format!("{path}/");
        if paths
            .range(child.clone()..)
            .next()
            .is_some_and(|p| p.starts_with(&child))
        {
            return Err(
                "overlapping canonical targets; prefix preview requires separate mounts".into(),
            );
        }
    }
    Ok(serde_json::json!({
        "prefix":prefix, "status":"proposed_only", "mappings":candidates,
        "non_native_or_root_skipped":skipped, "native_types_verified":false,
        "registered_identity_verified":false, "server_collision_check_pending":true
    }))
}

/// A compare-and-swap dry-run receipt binds the exact immutable source
/// snapshot and sidecar bytes, without displaying or writing their contents.
/// Future mutation must independently re-read and validate under the root lock.
pub(super) fn migrate(
    path: &Path,
    snapshot: &super::sources::Snapshot,
    config: &super::Config,
    target: &str,
    expect: Option<&str>,
    prefix: Option<&str>,
) -> crate::Result<serde_json::Value> {
    let (mut receipt, sidecar) = plan(path, config, target)?;
    let (destination, host) = config
        .host(target)
        .map_err(|_| "unknown configured target")?;
    let bytes = if let Some(prefix) = prefix {
        receipt["publication_prefix"] = prefix_preview(prefix, config, host)?;
        serde_json::to_vec(&(
            "ssmcp-layout-prefix-preview-v1",
            destination,
            snapshot,
            sidecar,
            prefix,
        ))?
    } else {
        serde_json::to_vec(&("ssmcp-layout-migrate-v2", destination, snapshot, sidecar))?
    };
    let revision = data_encoding::HEXLOWER
        .encode(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref());
    if expect.is_some_and(|value| value != revision) {
        return Err("configuration or layout sidecar changed; refresh migration preview".into());
    }
    receipt["migration"] = serde_json::json!({
        "dry_run": true, "revision":revision, "writes":0, "proposed_schema":2,
        "proposed_layout":"fhs", "native_sources_unchanged":true,
        "personal_aliases_require_owner_binding":true,
        "server_collision_check_pending": true
    });
    Ok(receipt)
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
                layout: Layout::Fhs,
                aliases: vec![]
            })
        );
        for config in [
            "schema=3\nlayout='fhs'",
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
        assert_eq!(
            parse_target(Layout::Fhs, "/mnt/${HOSTNAME}/home", "${HOSTNAME}"),
            Ok(MountTarget::DevicePath("/home".into()))
        );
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
