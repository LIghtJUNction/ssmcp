//! Android module status persistence, localized labels, and module.prop description formatting.
use crate::Result;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::PathBuf};

use super::{atomic_write, traffic};

pub(super) const STATUS_FILE: &str = "status.json";

#[derive(Clone, Copy)]
pub(super) enum Locale {
    English,
    Chinese,
}

impl Locale {
    pub(super) fn for_tag(tag: &str) -> Self {
        match tag.split(['-', '_', '.']).next() {
            Some("zh") => Self::Chinese,
            _ => Self::English,
        }
    }

    pub(super) fn messages(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let text = match self {
            Self::English => include_str!("../android-en.txt"),
            Self::Chinese => include_str!("../android-zh-CN.txt"),
        };
        text.lines().filter_map(|line| line.split_once('='))
    }

    pub(super) fn text(self, key: &str) -> &'static str {
        self.messages()
            .find_map(|(name, value)| (name == key).then_some(value))
            .expect("missing Android locale key")
    }
}

// Module managers may display only a short, plain-text description. Keep the
// localized, per-receiver details in status.json rather than publishing them here.
pub(super) fn module_description(state: &str, servers: &BTreeMap<String, usize>) -> String {
    let (zh, en) = match state {
        "connected" => ("已连接", "connected"),
        "partial" => ("部分连接", "partly connected"),
        "connecting" => ("连接中", "connecting"),
        "stopped" => ("已停止", "stopped"),
        "failed" => ("连接失败", "failed"),
        _ => unreachable!("validated Android status"),
    };
    let count = if servers.is_empty() || matches!(state, "stopped" | "failed") {
        String::new()
    } else {
        format!(
            " {}/{}",
            servers.values().filter(|count| **count > 0).count(),
            servers.len()
        )
    };
    format!(
        "安全资源共享 · {zh}{count} | MCP gateway · {en}{count} | https://github.com/LIghtJUNction/ssmcp"
    )
}

pub(in crate::client) struct Status {
    pub(super) module: PathBuf,
    pub(super) state: PathBuf,
    pub(super) locale: Locale,
}

impl Status {
    pub(in crate::client) fn new(module: PathBuf, state: PathBuf) -> Self {
        let language = std::env::var("SSMCP_LANG").unwrap_or_default();
        Self {
            module,
            state,
            locale: Locale::for_tag(&language),
        }
    }

    pub(in crate::client) fn update(&self, state: &str, server: Option<&str>) -> Result<()> {
        self.update_connections(state, server, &Default::default())
    }

    pub(super) fn update_connections(
        &self,
        state: &str,
        server: Option<&str>,
        servers: &BTreeMap<String, usize>,
    ) -> Result<()> {
        let description = match (state, server) {
            (kind @ ("connected" | "partial"), Some(server)) if !server.contains(['\r', '\n']) => {
                self.locale
                    .text(if kind == "partial" {
                        "status_partial"
                    } else {
                        "status_connected"
                    })
                    .replace("{server}", server)
            }
            ("connecting", None) => self.locale.text("status_connecting").to_owned(),
            ("stopped", None) => self.locale.text("status_stopped").to_owned(),
            ("failed", None) => self.locale.text("status_failed").to_owned(),
            _ => return Err("invalid Android status".into()),
        };
        let connections: Vec<_> = servers
            .iter()
            .map(|(target, count)| json!({"target": target, "connected": *count > 0}))
            .collect();
        let data = json!({"state": state, "server": server, "description": description, "connections": connections});
        atomic_write(
            &self.state.join(STATUS_FILE),
            &serde_json::to_vec(&data)?,
            0o600,
        )?;
        let metadata = self.module.join("module.prop");
        let current = fs::read_to_string(&metadata)?;
        let mut updated = String::new();
        for line in current.lines() {
            if !line.starts_with("description=") {
                updated.push_str(line);
                updated.push('\n');
            }
        }
        updated.push_str(&format!(
            "description={}\n",
            module_description(state, servers)
        ));
        if updated != current {
            atomic_write(&metadata, updated.as_bytes(), 0o644)?;
        }
        Ok(())
    }

    pub(in crate::client) fn read(&self) -> Value {
        let mut status = self.read_connection();
        status["traffic"] = traffic::view(&self.state);
        status
    }

    fn read_connection(&self) -> Value {
        let active = fs::read_to_string(self.state.join("supervisor.pid"))
            .ok()
            .and_then(|identity| {
                let (pid, start) = identity.trim().split_once(' ')?;
                let pid = pid.parse::<u32>().ok().filter(|pid| *pid > 1)?;
                let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                let actual = stat.rsplit_once(") ")?.1.split_whitespace().nth(19)?;
                Some(actual == start)
            })
            .unwrap_or(false);
        if active
            && let Ok(bytes) = fs::read(self.state.join(STATUS_FILE))
            && let Ok(status) = serde_json::from_slice(&bytes)
        {
            return status;
        }
        json!({"state": "stopped", "server": null, "description": self.locale.text("status_stopped")})
    }
}
