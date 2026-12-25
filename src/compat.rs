//! Compatibility checks, deprecation registry, and structured agent warnings.
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Deprecation {
    pub(crate) id: &'static str,
    pub(crate) severity: Severity,
    pub(crate) subject: &'static str,
    pub(crate) replacement: &'static str,
    pub(crate) sunset_version: &'static str,
    pub(crate) sunset_date: &'static str,
    pub(crate) doc: &'static str,
    pub(crate) message: &'static str,
}

/// Authoritative registry of deprecated configuration keys and version skew rules.
/// Keep synchronized with `docs/deprecation-and-compatibility.md`.
pub(crate) const DEPRECATIONS: &[Deprecation] = &[
    Deprecation {
        id: "CFG_PUBLISHER_NAME_DEPRECATED",
        severity: Severity::Warning,
        subject: "publisher_name",
        replacement: "prefix = \"/<device>\" (or prefix = \"${HOSTNAME}\")",
        sunset_version: "0.32.0",
        sunset_date: "2027-03-31",
        doc: "docs/deprecation-and-compatibility.md",
        message: "The `publisher_name` config key is deprecated; migrate to `prefix` before the sunset deadline.",
    },
    Deprecation {
        id: "VER_CLIENT_BEHIND",
        severity: Severity::Warning,
        subject: "ssmcp",
        replacement: "ssmcp update",
        sunset_version: "0.32.0",
        sunset_date: "2027-03-31",
        doc: "docs/deprecation-and-compatibility.md",
        message: "Publisher version is older than the peer/relay version; upgrade to avoid compatibility drift.",
    },
    Deprecation {
        id: "VER_SERVER_BEHIND",
        severity: Severity::Warning,
        subject: "ssmcpd",
        replacement: "upgrade ssmcpd to match ssmcp",
        sunset_version: "0.32.0",
        sunset_date: "2027-03-31",
        doc: "docs/deprecation-and-compatibility.md",
        message: "Relay version is older than the publisher version; upgrade the relay daemon.",
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompatibilityWarning {
    pub(crate) id: &'static str,
    pub(crate) severity: Severity,
    pub(crate) target: String,
    pub(crate) message: String,
    pub(crate) replacement: &'static str,
    pub(crate) sunset_version: &'static str,
    pub(crate) sunset_date: &'static str,
    pub(crate) doc: &'static str,
}

impl CompatibilityWarning {
    pub(crate) fn from_deprecation(
        dep: &Deprecation,
        target: impl Into<String>,
        message: String,
    ) -> Self {
        Self {
            id: dep.id,
            severity: dep.severity,
            target: target.into(),
            message,
            replacement: dep.replacement,
            sunset_version: dep.sunset_version,
            sunset_date: dep.sunset_date,
            doc: dep.doc,
        }
    }

    /// Concise, machine-readable and agent-actionable warning line.
    pub(crate) fn format_line(&self) -> String {
        format!(
            "[SSMCP COMPAT {}] {} ({}): {} Replacement: {}. Sunset: v{} / {}. See {}.",
            self.severity.as_str().to_ascii_uppercase(),
            self.id,
            self.target,
            self.message,
            self.replacement,
            self.sunset_version,
            self.sunset_date,
            self.doc
        )
    }
}

/// Deduplicates repeated `(warning_id, target)` notices within a single session.
#[derive(Default)]
pub(crate) struct SessionDedup {
    seen: HashSet<(String, String)>,
}

impl SessionDedup {
    pub(crate) fn should_emit(&mut self, warning: &CompatibilityWarning) -> bool {
        self.seen
            .insert((warning.id.to_owned(), warning.target.clone()))
    }
}

#[cfg(test)]
pub(crate) fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Compare local publisher/client version against a peer/relay version.
#[cfg(test)]
pub(crate) fn check_version_skew(
    local_version: &str,
    peer_version: &str,
    peer_target: &str,
) -> Option<CompatibilityWarning> {
    let local = parse_semver(local_version)?;
    let peer = parse_semver(peer_version)?;
    if local < peer {
        let dep = &DEPRECATIONS[1];
        Some(CompatibilityWarning::from_deprecation(
            dep,
            peer_target,
            format!(
                "local {local_version} < peer {peer_version}: {}",
                dep.message
            ),
        ))
    } else if local > peer {
        let dep = &DEPRECATIONS[2];
        Some(CompatibilityWarning::from_deprecation(
            dep,
            peer_target,
            format!(
                "local {local_version} > peer {peer_version}: {}",
                dep.message
            ),
        ))
    } else {
        None
    }
}

/// Scan TOML configuration text for deprecated keys and return structured warnings.
pub(crate) fn check_config_deprecations(
    source_label: &str,
    raw_toml: &str,
) -> Vec<CompatibilityWarning> {
    let Ok(doc) = toml::from_str::<toml::Table>(raw_toml) else {
        return Vec::new();
    };
    let dep = &DEPRECATIONS[0];
    let mut warnings = Vec::new();
    if doc.contains_key("publisher_name") {
        warnings.push(CompatibilityWarning::from_deprecation(
            dep,
            source_label,
            dep.message.to_owned(),
        ));
    }
    if let Some(hosts) = doc.get("hosts").and_then(toml::Value::as_table) {
        for (name, value) in hosts {
            if value
                .as_table()
                .is_some_and(|table| table.contains_key("publisher_name"))
            {
                warnings.push(CompatibilityWarning::from_deprecation(
                    dep,
                    format!("{source_label} [hosts.\"{name}\"]"),
                    dep.message.to_owned(),
                ));
            }
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_and_version_skew_detect_drift() {
        assert_eq!(parse_semver("0.30.18"), Some((0, 30, 18)));
        assert_eq!(parse_semver("v1.2.3-rc.1"), Some((1, 2, 3)));
        assert_eq!(parse_semver("invalid"), None);
        assert!(check_version_skew("0.30.18", "0.30.18", "archczy").is_none());
        let behind = check_version_skew("0.30.16", "0.30.18", "archczy").unwrap();
        assert_eq!(behind.id, "VER_CLIENT_BEHIND");
        assert!(behind.format_line().contains("2027-03-31"));
        let ahead = check_version_skew("0.31.0", "0.30.18", "archczy").unwrap();
        assert_eq!(ahead.id, "VER_SERVER_BEHIND");
    }

    #[test]
    fn config_deprecations_flag_publisher_name_and_dedup() {
        let legacy =
            "publisher_name = \"light\"\n[hosts.\"a@b.example\"]\npublisher_name = \"x\"\n";
        let warnings = check_config_deprecations("config.toml", legacy);
        assert_eq!(warnings.len(), 2);
        assert!(
            warnings
                .iter()
                .all(|w| w.id == "CFG_PUBLISHER_NAME_DEPRECATED")
        );
        assert!(warnings[0].format_line().contains("prefix ="));

        let modern = "prefix = \"/light\"\n";
        assert!(check_config_deprecations("config.toml", modern).is_empty());

        let mut dedup = SessionDedup::default();
        assert!(dedup.should_emit(&warnings[0]));
        assert!(!dedup.should_emit(&warnings[0]));
        assert!(dedup.should_emit(&warnings[1]));
    }
}
