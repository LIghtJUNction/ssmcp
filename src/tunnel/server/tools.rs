//! Configurable top-level MCP tool registry for the SSMCP receiver.
//!
//! Each top-level tool (`shell`, `receive_file`, `wait_event`) keeps its own
//! descriptor and execution logic in its dedicated module. This registry
//! centralizes exposure, naming, descriptions, root-scope gating, and dispatch
//! resolution so server tools can be configured and iterated independently.

use std::{path::Path, sync::Arc};

use serde::Deserialize;
use serde_json::{Value, json};

use super::wasmcp::{WasmPluginConfig, WasmRegistry, WasmToolTarget};
use crate::Result;

const MAX_NAME_LEN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ToolId {
    Shell,
    ReceiveFile,
    WaitEvent,
}

impl ToolId {
    pub(super) const ALL: [Self; 3] = [Self::Shell, Self::ReceiveFile, Self::WaitEvent];

    pub(super) const fn canonical_name(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::ReceiveFile => "receive_file",
            Self::WaitEvent => "wait_event",
        }
    }

    pub(super) const fn default_enabled(self) -> bool {
        true
    }

    pub(super) const fn default_root_only(self) -> bool {
        matches!(self, Self::ReceiveFile)
    }

    fn base_descriptor(self) -> Value {
        match self {
            Self::Shell => {
                let mut tool = crate::shell_program::tool();
                super::transfer::decorate_shell(&mut tool);
                tool
            }
            Self::ReceiveFile => super::transfer::receive_descriptor(),
            Self::WaitEvent => super::transfer::wait_event_descriptor(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ToolOverride {
    pub(crate) enabled: Option<bool>,
    pub(crate) name: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) root_only: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ToolsConfig {
    pub(crate) shell: ToolOverride,
    pub(crate) receive_file: ToolOverride,
    pub(crate) wait_event: ToolOverride,
    #[serde(default)]
    pub(crate) wasm: Vec<WasmPluginConfig>,
}

impl ToolsConfig {
    pub(crate) fn resolve_relative(&mut self, base: &Path) {
        for plugin in &mut self.wasm {
            plugin.resolve_relative(base);
        }
    }

    fn override_for(&self, id: ToolId) -> &ToolOverride {
        match id {
            ToolId::Shell => &self.shell,
            ToolId::ReceiveFile => &self.receive_file,
            ToolId::WaitEvent => &self.wait_event,
        }
    }

    pub(crate) fn validate(&self) -> Result<Vec<String>> {
        let registry = ToolRegistry::from_config(self)?;
        Ok(registry
            .enabled_names()
            .into_iter()
            .map(str::to_owned)
            .collect())
    }
}

#[derive(Clone, Debug)]
struct ToolEntry {
    id: ToolId,
    enabled: bool,
    name: String,
    description: Option<String>,
    root_only: bool,
}

impl ToolEntry {
    fn from_override(id: ToolId, ov: &ToolOverride) -> Result<Self> {
        let name = match ov.name.as_deref() {
            Some(raw) => {
                validate_tool_name(raw)?;
                raw.to_owned()
            }
            None => id.canonical_name().to_owned(),
        };
        if let Some(desc) = ov.description.as_deref()
            && desc.trim().is_empty()
        {
            return Err(format!(
                "tools.{}.description must not be empty",
                id.canonical_name()
            )
            .into());
        }
        Ok(Self {
            id,
            enabled: ov.enabled.unwrap_or_else(|| id.default_enabled()),
            name,
            description: ov.description.clone(),
            root_only: ov.root_only.unwrap_or_else(|| id.default_root_only()),
        })
    }

    fn apply_overrides(&self, tool: &mut Value, instructions: Option<&str>) {
        tool["name"] = json!(self.name);
        if let Some(desc) = &self.description {
            tool["description"] = json!(desc);
        } else if self.id == ToolId::Shell
            && let Some(prefix) = instructions
        {
            tool["description"] = json!(format!(
                "{prefix} {}",
                tool["description"].as_str().unwrap_or_default()
            ));
        }
    }
}

fn validate_tool_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > MAX_NAME_LEN
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return Err(format!(
            "invalid tool name '{name}': must be 1-{MAX_NAME_LEN} ASCII alphanumeric, '_' or '-' characters"
        )
        .into());
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub(super) struct ToolRegistry {
    entries: [ToolEntry; 3],
    wasm: Arc<WasmRegistry>,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::from_config(&ToolsConfig::default()).expect("default tools config is valid")
    }
}

impl ToolRegistry {
    pub(super) fn from_config(config: &ToolsConfig) -> Result<Self> {
        let entries = [
            ToolEntry::from_override(ToolId::Shell, config.override_for(ToolId::Shell))?,
            ToolEntry::from_override(
                ToolId::ReceiveFile,
                config.override_for(ToolId::ReceiveFile),
            )?,
            ToolEntry::from_override(ToolId::WaitEvent, config.override_for(ToolId::WaitEvent))?,
        ];
        // Reject duplicate exposed names among enabled built-in tools.
        for i in 0..entries.len() {
            if !entries[i].enabled {
                continue;
            }
            for j in (i + 1)..entries.len() {
                if entries[j].enabled && entries[i].name == entries[j].name {
                    return Err(format!(
                        "duplicate enabled tool name '{}' for {} and {}",
                        entries[i].name,
                        entries[i].id.canonical_name(),
                        entries[j].id.canonical_name()
                    )
                    .into());
                }
            }
        }
        let wasm = WasmRegistry::load(&config.wasm)?;
        for entry in &entries {
            if entry.enabled && wasm.resolve(&entry.name).is_some() {
                return Err(format!(
                    "duplicate enabled tool name '{}' between built-in {} and wasmcp plugin",
                    entry.name,
                    entry.id.canonical_name()
                )
                .into());
            }
        }
        Ok(Self {
            entries,
            wasm: Arc::new(wasm),
        })
    }

    fn entry(&self, id: ToolId) -> &ToolEntry {
        match id {
            ToolId::Shell => &self.entries[0],
            ToolId::ReceiveFile => &self.entries[1],
            ToolId::WaitEvent => &self.entries[2],
        }
    }

    pub(super) fn resolve(&self, exposed_name: &str) -> Option<ToolId> {
        self.entries
            .iter()
            .find(|entry| entry.enabled && entry.name == exposed_name)
            .map(|entry| entry.id)
    }

    pub(super) fn resolve_wasm(&self, exposed_name: &str) -> Option<WasmToolTarget> {
        self.wasm.resolve(exposed_name).cloned()
    }

    pub(super) fn handles(&self, exposed_name: &str) -> bool {
        self.resolve(exposed_name).is_some() || self.wasm.resolve(exposed_name).is_some()
    }

    pub(super) async fn call_wasm(
        &self,
        target: &WasmToolTarget,
        arguments: Value,
        session_id: Option<String>,
        protocol_version: String,
    ) -> Value {
        self.wasm
            .call(target, arguments, session_id, protocol_version)
            .await
    }

    #[cfg(test)]
    pub(super) fn is_enabled(&self, id: ToolId) -> bool {
        self.entry(id).enabled
    }

    pub(super) fn is_root_only(&self, id: ToolId) -> bool {
        self.entry(id).root_only
    }

    pub(super) fn enabled_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .entries
            .iter()
            .filter(|entry| entry.enabled)
            .map(|entry| entry.name.as_str())
            .collect();
        names.extend(self.wasm.enabled_names());
        names
    }

    pub(super) fn descriptor(&self, id: ToolId, instructions: Option<&str>) -> Value {
        let entry = self.entry(id);
        let mut tool = id.base_descriptor();
        entry.apply_overrides(&mut tool, instructions);
        tool
    }

    pub(super) fn list(&self, root: bool, instructions: Option<&str>) -> Value {
        let mut tools: Vec<Value> = ToolId::ALL
            .into_iter()
            .filter(|&id| {
                let entry = self.entry(id);
                entry.enabled && (root || !entry.root_only)
            })
            .map(|id| self.descriptor(id, instructions))
            .collect();
        tools.extend(self.wasm.descriptors(root));
        json!({"tools": tools})
    }

    /// Filter and decorate a publisher-returned `tools/list` array according to
    /// the receiver's configured top-level tools.
    pub(super) fn decorate_listed(&self, tools: &mut Vec<Value>, root: bool) {
        let shell_entry = self.entry(ToolId::Shell);
        if shell_entry.enabled && (root || !shell_entry.root_only) {
            tools.retain(|tool| tool["name"] == ToolId::Shell.canonical_name());
            for tool in tools.iter_mut() {
                // The receiver can translate interpreter to exec for older publishers.
                tool["inputSchema"]["properties"]["interpreter"] =
                    crate::shell_program::tool()["inputSchema"]["properties"]["interpreter"].take();
                super::transfer::decorate_shell(tool);
                shell_entry.apply_overrides(tool, None);
            }
        } else {
            tools.clear();
        }
        for id in [ToolId::ReceiveFile, ToolId::WaitEvent] {
            let entry = self.entry(id);
            if entry.enabled && (root || !entry.root_only) {
                tools.push(self.descriptor(id, None));
            }
        }
        tools.extend(self.wasm.descriptors(root));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_existing_tool_surface() {
        let reg = ToolRegistry::default();
        let root = reg.list(true, Some("INSTR"));
        let scoped = reg.list(false, Some("INSTR"));
        assert_eq!(root["tools"].as_array().unwrap().len(), 3);
        assert_eq!(root["tools"][0]["name"], "shell");
        assert!(
            root["tools"][0]["description"]
                .as_str()
                .unwrap()
                .starts_with("INSTR ")
        );
        assert_eq!(root["tools"][1]["name"], "receive_file");
        assert_eq!(root["tools"][2]["name"], "wait_event");
        assert_eq!(scoped["tools"].as_array().unwrap().len(), 2);
        assert_eq!(scoped["tools"][0]["name"], "shell");
        assert_eq!(scoped["tools"][1]["name"], "wait_event");
        assert_eq!(reg.resolve("shell"), Some(ToolId::Shell));
        assert_eq!(reg.resolve("receive_file"), Some(ToolId::ReceiveFile));
        assert_eq!(reg.resolve("wait_event"), Some(ToolId::WaitEvent));
        assert_eq!(reg.resolve("unknown"), None);
    }

    #[test]
    fn overrides_rename_disable_and_regroup() {
        let cfg: ToolsConfig = toml::from_str(
            r#"
[shell]
name = "fs_shell"
description = "Custom shell desc"

[receive_file]
enabled = false

[wait_event]
root_only = true
name = "watch"
"#,
        )
        .unwrap();
        let reg = ToolRegistry::from_config(&cfg).unwrap();
        assert!(!reg.is_enabled(ToolId::ReceiveFile));
        assert_eq!(reg.resolve("shell"), None);
        assert_eq!(reg.resolve("fs_shell"), Some(ToolId::Shell));
        assert_eq!(reg.resolve("receive_file"), None);
        assert_eq!(reg.resolve("watch"), Some(ToolId::WaitEvent));
        assert!(reg.is_root_only(ToolId::WaitEvent));

        let root = reg.list(true, Some("IGNORED"));
        assert_eq!(root["tools"].as_array().unwrap().len(), 2);
        assert_eq!(root["tools"][0]["name"], "fs_shell");
        assert_eq!(root["tools"][0]["description"], "Custom shell desc");
        assert_eq!(root["tools"][1]["name"], "watch");

        let scoped = reg.list(false, Some("IGNORED"));
        assert_eq!(scoped["tools"].as_array().unwrap().len(), 1);
        assert_eq!(scoped["tools"][0]["name"], "fs_shell");
    }

    #[test]
    fn validation_rejects_bad_and_duplicate_names() {
        let bad: ToolsConfig = toml::from_str("[shell]\nname = \"bad name\"\n").unwrap();
        assert!(bad.validate().is_err());

        let dup: ToolsConfig =
            toml::from_str("[shell]\nname = \"same\"\n[wait_event]\nname = \"same\"\n").unwrap();
        assert!(dup.validate().is_err());

        let dup_disabled: ToolsConfig = toml::from_str(
            "[shell]\nname = \"same\"\n[wait_event]\nenabled = false\nname = \"same\"\n",
        )
        .unwrap();
        assert!(dup_disabled.validate().is_ok());

        let empty_desc: ToolsConfig = toml::from_str("[shell]\ndescription = \"   \"\n").unwrap();
        assert!(empty_desc.validate().is_err());
    }

    #[test]
    fn decorate_listed_respects_config() {
        let cfg: ToolsConfig = toml::from_str(
            r#"
[shell]
name = "exec_shell"

[wait_event]
enabled = false
"#,
        )
        .unwrap();
        let reg = ToolRegistry::from_config(&cfg).unwrap();
        let mut tools = vec![
            json!({"name":"shell","description":"orig","inputSchema":{"type":"object","properties":{}}}),
            json!({"name":"other","description":"drop"}),
        ];
        reg.decorate_listed(&mut tools, true);
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["name"], "exec_shell");
        assert_eq!(tools[1]["name"], "receive_file");
    }
}
