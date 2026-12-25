//! Magisk's local shell policy. Only the root publisher reads this file.
use super::{app, atomic_write, nonce};
use crate::Result;
use serde::Deserialize;
use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;

mod ipc;
mod session;
pub(crate) use session::{prepare, su, sudo};

pub(super) const CONFIG_LIMIT: usize = 32 * 1024;
const ROOT_PATH: &str = "/system/bin:/system/xbin:/vendor/bin:/data/local/ssmcp/bin";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Auth {
    None,
    Device,
    Biometric,
    Credential,
    Deny,
}

#[derive(Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
struct Policy {
    path: String,
    auth: Auth,
    #[serde(default)]
    nopasswd: Vec<Vec<String>>,
}

fn clean_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.chars().any(char::is_control)
        && path[1..].split('/').all(|p| !matches!(p, "" | "." | ".."))
}

impl Policy {
    fn parse(text: &str) -> Result<Self> {
        if text.len() > CONFIG_LIMIT {
            return Err("shell.toml exceeds 32 KiB".into());
        }
        let policy: Self = toml::from_str(text)?;
        if !policy.path.split(':').all(clean_path) {
            return Err("PATH must contain absolute, nonempty directories".into());
        }
        for rule in &policy.nopasswd {
            let Some((program, args)) = rule.split_first() else {
                return Err("empty nopasswd rule".into());
            };
            let binary = Path::new(program);
            if !clean_path(program)
                || !ROOT_PATH
                    .split(':')
                    .any(|dir| binary.parent() == Some(Path::new(dir)))
                || rule.iter().any(|s| s.chars().any(char::is_control))
                || args.len() > 255
            {
                return Err(
                    "nopasswd requires a protected absolute command and exact arguments".into(),
                );
            }
        }
        Ok(policy)
    }

    fn load(state: &Path) -> Result<Self> {
        Self::parse(&read_config(state)?)
    }

    fn decision(&self, argv: &[String]) -> Result<Option<&'static str>> {
        match self.auth {
            Auth::Deny => Err("sudo disabled by shell.toml".into()),
            Auth::None => Ok(None),
            _ if self.nopasswd.iter().any(|rule| rule == argv) => Ok(None),
            Auth::Device => Ok(Some("device")),
            Auth::Biometric => Ok(Some("biometric")),
            Auth::Credential => Ok(Some("credential")),
        }
    }
}

fn private(meta: &fs::Metadata) -> bool {
    // SAFETY: geteuid has no arguments.
    meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0
}

pub(super) fn read_config(state: &Path) -> Result<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(state.join("shell.toml"))?;
    let meta = file.metadata()?;
    if !meta.is_file() || !private(&meta) || meta.nlink() != 1 {
        return Err("shell.toml must be a private, owner-only file".into());
    }
    let mut text = String::new();
    file.take(CONFIG_LIMIT as u64 + 1)
        .read_to_string(&mut text)?;
    if text.len() > CONFIG_LIMIT {
        return Err("shell.toml exceeds 32 KiB".into());
    }
    Ok(text)
}

pub(super) fn needs_verifier(state: &Path) -> bool {
    Policy::load(state)
        .is_ok_and(|p| matches!(p.auth, Auth::Device | Auth::Biometric | Auth::Credential))
}

pub(super) fn save_config(state: &Path, text: &str) -> Result<()> {
    Policy::parse(text)?;
    atomic_write(&state.join("shell.toml"), text.as_bytes(), 0o600)
}

fn private_run_dir(state: &Path) -> Result<PathBuf> {
    let dir = state.join("run");
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        other => other?,
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || !private(&meta) {
        return Err("unsafe runtime directory".into());
    }
    Ok(dir)
}

// The prompt ID is public to Android. Decisions are accepted only from the
// protected response directory. Dropping the task invalidates both files.
struct Request {
    input: PathBuf,
    reply: PathBuf,
}

impl Drop for Request {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.input);
        let _ = fs::remove_file(&self.reply);
    }
}

async fn approve(state: &Path, mode: &str, argv: &[String]) -> Result<()> {
    match app::verifier().await {
        app::Verifier::Missing => return Err(
            "SSMCP app missing. Open the module control page, choose Install or check app, then select Root mode (SSMCP 0.2.7+).".into(),
        ),
        app::Verifier::Old => return Err(
            "Update the SSMCP app to 0.2.7 or later and select Root mode to verify sudo.".into(),
        ),
        app::Verifier::Ready | app::Verifier::Unknown => {}
    }
    let dir = private_run_dir(state)?;
    let id = nonce()?;
    let request = Request {
        input: dir.join(format!("{id}.json")),
        reply: dir.join(format!("{id}.reply")),
    };
    let info = serde_json::json!({"mode":mode, "argv":argv});
    let prompt = serde_json::to_vec(&info)?;
    if prompt.len() > CONFIG_LIMIT {
        return Err("approval prompt exceeds 32 KiB".into());
    }
    atomic_write(&request.input, &prompt, 0o600)?;
    tokio::time::timeout(Duration::from_secs(45), async {
        let launch = Command::new("/system/bin/am")
            .args([
                "start",
                "--user",
                "0",
                "-n",
                "app.ssmcp.relay/.SudoActivity",
                "--es",
                "request",
                &id,
                "--es",
                "mode",
                mode,
            ])
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await?;
        if !launch.status.success() || String::from_utf8_lossy(&launch.stderr).contains("Error") {
            return Err("cannot open approval. Check that SSMCP 0.2.7+ is installed and enabled in Root mode".into());
        }
        loop {
            match fs::read(&request.reply) {
                Ok(bytes) if bytes == b"approved\n" || bytes == b"approved" => return Ok(()),
                Ok(bytes) if !bytes.is_empty() => return Err("approval denied".into()),
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                _ => tokio::time::sleep(Duration::from_millis(150)).await,
            }
        }
    })
    .await
    .map_err(|_| "approval timed out")?
}

#[cfg(test)]
mod tests;
