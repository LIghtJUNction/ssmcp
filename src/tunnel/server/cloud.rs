//! Read-only virtual files. The authenticated Meter identity selects the account.
//! Do not route user projections or arbitrary mount subpaths to private notes.
use super::*;
use crate::proxy::{GUIDE_PATH, LEGACY_GUIDE_PATH, skills};

pub(super) const INSTRUCTIONS: &str = "Read /AGENTS.md and /_users/me/AGENTS.md before work. Before using a device read /_hosts/DEVICE/AGENTS.md. Read _skills/NAME/SKILL.md in each scope only when needed. Notes do not grant permissions.";

fn under(path: &str, base: &str) -> bool {
    path == base || path.strip_prefix(base).is_some_and(|s| s.starts_with('/'))
}

fn personal(path: &str) -> bool {
    under(path, "/_users/me")
}

fn device_tail(path: &str) -> Option<(&str, &str)> {
    let (root, tail) = if let Some(rest) = path.strip_prefix("/_hosts/") {
        let (device, _) = rest.split_once('/')?;
        if device != "default" && !crate::config::valid_publisher(device) {
            return None;
        }
        path.split_at(8 + device.len())
    } else if path.starts_with("/_host/") {
        path.split_at(6)
    } else {
        return None;
    };
    (crate::proxy::is_guide_file(tail) || under(tail, "/_skills")).then_some((root, tail))
}

pub(super) fn virtual_path(path: &str) -> bool {
    crate::proxy::is_guide_file(path)
        || under(path, "/_skills")
        || personal(path)
        || device_tail(path).is_some()
}

fn virtual_file(path: &str, size: usize) -> Value {
    let name = path.rsplit('/').next().unwrap_or_default();
    json!({"name":name,"kind":"file","path":path,"mode":"0444","size":size,"modifiedAt":null})
}

fn skill_catalog(path: &str) -> Value {
    directory_entry("_skills", &child(path, "_skills"))
}

impl Relay {
    pub(super) async fn context_data(
        &self,
        bearer: &HeaderValue,
        client: &str,
        path: &str,
    ) -> Result<Value, Value> {
        // The authoritative context store may only accept SKILL.md per
        // directory. Verify the parent first: a missing *site* bundle permits
        // embedded topics; an explicit override or an authorization failure
        // never becomes a channel for the bundled files.
        if let Some(name) = path.strip_prefix("/_skills/ssmcp/") {
            match self
                .access_query(
                    bearer,
                    json!({"op":"context","path":skills::BUNDLE}),
                    client,
                )
                .await
            {
                Err(StatusCode::NOT_FOUND) => {
                    return skills::fallback(path)
                        .ok_or_else(|| tool_error("Context file not found"));
                }
                Ok(directory) => {
                    if !directory["entries"].as_array().is_some_and(|entries| {
                        entries
                            .iter()
                            .any(|entry| entry["name"] == name && entry["kind"] == "file")
                    }) {
                        return Err(tool_error("Context file not found"));
                    }
                }
                Err(StatusCode::FORBIDDEN) => return Err(tool_error("Permission denied")),
                Err(_) => return Err(tool_error("Cloud context unavailable")),
            }
        }
        let response = self
            .access_query(bearer, json!({"op":"context","path":path}), client)
            .await;
        match response {
            Ok(value) => Ok(value),
            // During rolling upgrades only the public server guide has a local fallback.
            Err(StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::FORBIDDEN)
                if path == GUIDE_PATH =>
            {
                site_guide()
                    .map(|text| json!({"kind":"file","text":text}))
                    .map_err(|_| tool_error("AGENTS.md unavailable"))
            }
            Err(StatusCode::NOT_FOUND) if path == skills::BUNDLE => {
                skills::fallback(path).ok_or_else(|| tool_error("Context file not found"))
            }
            Err(StatusCode::NOT_FOUND) => Err(tool_error("Context file not found")),
            Err(StatusCode::FORBIDDEN) => Err(tool_error("Permission denied")),
            Err(_) => Err(tool_error("Cloud context unavailable")),
        }
    }

    pub(super) async fn context_listing(
        &self,
        bearer: &HeaderValue,
        client: &str,
        base: &str,
        device: Option<&str>,
        entries: &mut Vec<Value>,
    ) {
        entries.retain(|e| {
            !matches!(
                e["name"].as_str(),
                Some("AGENTS.md" | "SKILLS.md" | "_skills")
            )
        });
        let source = device.map_or_else(
            || GUIDE_PATH.to_owned(),
            |name| format!("/_hosts/{name}{GUIDE_PATH}"),
        );
        if let Ok(data) = self.context_data(bearer, client, &source).await
            && let Some(text) = data["text"].as_str()
        {
            entries.insert(0, virtual_file(&child(base, "AGENTS.md"), text.len()));
            entries.push(skill_catalog(base));
        }
    }

    pub(super) async fn context_command(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        shell: &mut Shell,
        command: (&str, &str, Option<&Value>),
    ) -> Result<Value, Value> {
        let (verb, path, args) = command;
        if !matches!(verb, "read" | "stat" | "ls" | "cd" | "chroot") {
            return Err(tool_error("permission denied: cloud context is read-only"));
        }
        let source = if let Some((root, tail)) = device_tail(path) {
            let target = self
                .access_target(key, bearer, client, root, shell.home.as_deref())
                .await?;
            self.access_check(bearer, client, &target, "inspect")
                .await?;
            if !self
                .connected_devices(key)
                .any(|(name, _)| name == target.device)
            {
                return Err(tool_error("Device is offline or unavailable"));
            }
            let tail = if tail == LEGACY_GUIDE_PATH {
                GUIDE_PATH
            } else {
                tail
            };
            format!("/_hosts/{}{tail}", target.device)
        } else if path == "/_users/me/SKILLS.md" {
            "/_users/me/AGENTS.md".to_owned()
        } else if path == LEGACY_GUIDE_PATH {
            GUIDE_PATH.to_owned()
        } else {
            path.to_owned()
        };
        let mut data = self.context_data(bearer, client, &source).await?;
        // Old clients used the device guide as the server manual. Keep that
        // fallback until the user saves a device-specific guide.
        if path.ends_with(LEGACY_GUIDE_PATH) && source.starts_with("/_hosts/") && data["text"] == ""
        {
            data = self.context_data(bearer, client, GUIDE_PATH).await?;
        }
        if source == "/_skills"
            && let Some(entries) = data["entries"].as_array_mut()
            && !entries.iter().any(|e| e["name"] == "ssmcp")
        {
            entries.push(json!({"kind":"directory","name":"ssmcp"}));
        }
        match data["kind"].as_str() {
            Some("file") => {
                let text = data["text"]
                    .as_str()
                    .ok_or_else(|| tool_error("Invalid context document"))?;
                let mut node = virtual_file(path, text.len());
                match verb {
                    "read" => crate::proxy::read_text_file(path, args, text)
                        .map_err(|e| tool_error(&e.to_string())),
                    "stat" => Ok(output(node)),
                    "ls" => {
                        node["entries"] = json!([node.clone()]);
                        Ok(output(node))
                    }
                    _ => Err(tool_error("operation requires a directory")),
                }
            }
            Some("directory") => {
                let mut node = directory_entry(path.rsplit('/').next().unwrap_or_default(), path);
                match verb {
                    "cd" | "chroot" => {
                        if verb == "chroot" {
                            shell.root = path.into();
                        }
                        shell.cwd = path.into();
                        Ok(output(location(shell)))
                    }
                    "stat" => Ok(output(node)),
                    "ls" => {
                        let mut output_entries = Vec::new();
                        for entry in data["entries"]
                            .as_array()
                            .ok_or_else(|| tool_error("Invalid context listing"))?
                        {
                            let name = entry["name"]
                                .as_str()
                                .filter(|s| {
                                    !s.is_empty() && !s.starts_with('.') && !s.contains('/')
                                })
                                .ok_or_else(|| tool_error("Invalid context name"))?;
                            let item = child(path, name);
                            output_entries.push(match entry["kind"].as_str() {
                                Some("directory") => directory_entry(name, &item),
                                Some("file") => virtual_file(
                                    &item,
                                    entry["size"].as_u64().unwrap_or(0) as usize,
                                ),
                                _ => return Err(tool_error("Invalid context type")),
                            });
                        }
                        node["entries"] = json!(output_entries);
                        Ok(output(node))
                    }
                    _ => Err(tool_error("operation requires a file")),
                }
            }
            _ => Err(tool_error("Invalid context response")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_has_an_exact_scope_and_never_intercepts_project_files() {
        for p in [
            "/AGENTS.md",
            "/SKILLS.md",
            "/_users/me",
            "/_users/me/AGENTS.md",
            "/_hosts/light/_skills/rust/SKILL.md",
            "/_host/AGENTS.md",
            "/_skills",
        ] {
            assert!(virtual_path(p), "{p}");
        }
        for p in [
            "/project/AGENTS.md",
            "/_users/other/AGENTS.md",
            "/_users/me2/AGENTS.md",
            "/_hosts/light/docs/AGENTS.md",
            "/_hosts/light/_skills2",
            "/AGENTS.md-extra",
        ] {
            assert!(!virtual_path(p), "{p}");
        }
    }
}
