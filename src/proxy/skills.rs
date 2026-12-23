//! Embedded, read-only SSMCP skill catalog. Site, account and device context
//! files remain separate; these are the built-in local and server fallback.
use serde_json::{Value, json};

pub(crate) const ROOT: &str = "/_skills";
pub(crate) const BUNDLE: &str = "/_skills/ssmcp";

const INDEX: &str = include_str!("../../skills/ssmcp/SKILL.md");
const TOPICS: &[(&str, &str)] = &[
    (
        "shell-basics.md",
        include_str!("../../skills/ssmcp/shell-basics.md"),
    ),
    (
        "agent-messaging.md",
        include_str!("../../skills/ssmcp/agent-messaging.md"),
    ),
    (
        "authorized-network.md",
        include_str!("../../skills/ssmcp/authorized-network.md"),
    ),
    (
        "p2mcp-harness.md",
        include_str!("../../skills/ssmcp/p2mcp-harness.md"),
    ),
    (
        "native-files.md",
        include_str!("../../skills/ssmcp/native-files.md"),
    ),
    (
        "media-transfer.md",
        include_str!("../../skills/ssmcp/media-transfer.md"),
    ),
    (
        "recovery.md",
        include_str!("../../skills/ssmcp/recovery.md"),
    ),
    ("android.md", include_str!("../../skills/ssmcp/android.md")),
    (
        "screenshots.md",
        include_str!("../../skills/ssmcp/screenshots.md"),
    ),
    (
        "permissions-human-actions.md",
        include_str!("../../skills/ssmcp/permissions-human-actions.md"),
    ),
];

pub(crate) fn under_catalog(path: &str) -> bool {
    path == ROOT
        || path
            .strip_prefix(ROOT)
            .is_some_and(|tail| tail.starts_with('/'))
}

pub(crate) fn directory(path: &str) -> bool {
    matches!(path, ROOT | BUNDLE)
}

pub(crate) fn document(path: &str) -> Option<&'static str> {
    let name = path.strip_prefix("/_skills/ssmcp/")?;
    if name == "SKILL.md" {
        Some(INDEX)
    } else {
        TOPICS
            .iter()
            .find(|(file, _)| *file == name)
            .map(|(_, text)| *text)
    }
}

pub(crate) fn children(path: &str) -> Option<Vec<&'static str>> {
    match path {
        ROOT => Some(vec!["ssmcp"]),
        BUNDLE => Some(
            std::iter::once("SKILL.md")
                .chain(TOPICS.iter().map(|(name, _)| *name))
                .collect(),
        ),
        _ => None,
    }
}

/// The built-in bundle is only used when the authoritative site context
/// reports its directory absent. It never fills in a user-supplied bundle.
pub(crate) fn fallback(path: &str) -> Option<Value> {
    if path == BUNDLE {
        Some(
            json!({"kind":"directory","entries":children(path)?.into_iter().map(|name| {
            let text = document(&format!("{BUNDLE}/{name}")).expect("embedded skill child");
            json!({"kind":"file","name":name,"size":text.len()})
        }).collect::<Vec<_>>()}),
        )
    } else {
        document(path).map(|text| json!({"kind":"file","text":text}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_is_small_and_topics_preserve_the_complete_legacy_manual() {
        let legacy = crate::proxy::DEFAULT_SKILLS;
        let main = legacy.find("# SSMCP usage").unwrap();
        // Each document preserves its complete consecutive source section.
        // Only blank lines between independent Markdown files are normalized.
        let mut remaining = &legacy[main..];
        for (_, topic) in TOPICS {
            remaining = remaining.strip_prefix(*topic).expect("exact legacy topic");
            remaining = remaining.trim_start_matches('\n');
        }
        assert!(remaining.is_empty());
        assert!(INDEX.len() < 1500);
        let names = children(BUNDLE).unwrap();
        assert_eq!(names.len(), TOPICS.len() + 1);
        for (name, text) in TOPICS {
            assert!(INDEX.contains(&format!("({name})")));
            assert!(INDEX.contains(&format!("read {BUNDLE}/{name}")));
            assert_eq!(document(&format!("{BUNDLE}/{name}")), Some(*text));
        }
        for path in [
            "/_skills/ssmcp/unknown.md",
            "/_skills/ssmcp/../SKILL.md",
            "/_skills/ssmcp/SKILL.md/child",
            "/_users/me/_skills/ssmcp/SKILL.md",
            "/_hosts/device/_skills/ssmcp/SKILL.md",
            "/_skills-extra/ssmcp/SKILL.md",
        ] {
            assert!(document(path).is_none(), "{path}");
            assert!(fallback(path).is_none(), "{path}");
        }
    }
}
