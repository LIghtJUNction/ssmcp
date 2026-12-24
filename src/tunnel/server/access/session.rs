//! Session, working-directory context, and per-owner quota management for access routing.
use super::super::hosts::tool_error;
use super::path::{normalized, path_within};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Mutex as AsyncMutex;

pub(super) const MAX_SESSIONS: usize = 16_384;
pub(super) const OWNER_SESSION_LIMIT: usize = 128;
pub(super) const IDLE: Duration = Duration::from_secs(3600);
pub(super) const CONTEXT_IDLE: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(in crate::tunnel::server) struct AccessSessions {
    pub(super) sessions: Mutex<HashMap<String, Session>>,
    pub(super) contexts: Mutex<HashMap<String, Session>>,
}

#[derive(Clone)]
pub(super) struct Session {
    pub(super) owner: String,
    pub(super) client: String,
    pub(super) endpoint: String,
    pub(super) activity: Instant,
    pub(super) shell: Arc<AsyncMutex<Shell>>,
}

pub(super) fn make_session_room(sessions: &mut HashMap<String, Session>, owner: &str) -> bool {
    if sessions.len() >= MAX_SESSIONS {
        return false;
    }
    if sessions
        .values()
        .filter(|entry| entry.owner == owner)
        .count()
        < OWNER_SESSION_LIMIT
    {
        return true;
    }
    let oldest = sessions
        .iter()
        .filter(|(_, entry)| entry.owner == owner)
        .filter_map(|(id, entry)| {
            entry
                .shell
                .clone()
                .try_lock_owned()
                .ok()
                .map(|guard| (id.clone(), entry.activity, guard))
        })
        .min_by_key(|(_, activity, _)| *activity);
    let Some((id, _, _guard)) = oldest else {
        return false;
    };
    // Keep the selected shell locked until its registry entry is removed.
    // Saved contexts retain their Arc and their original identity bindings.
    sessions.remove(&id);
    true
}

#[derive(Clone)]
pub(super) struct Shell {
    pub(super) root: String,
    pub(super) cwd: String,
    pub(super) home: Option<String>,
}

pub(super) fn valid_location(shell: &Shell) -> bool {
    normalized("/", "/", &shell.root).as_deref() == Ok(shell.root.as_str())
        && normalized("/", "/", &shell.cwd).as_deref() == Ok(shell.cwd.as_str())
        && path_within(&shell.root, &shell.cwd)
}

pub(super) fn resumable(current: &Shell, saved: &Shell) -> bool {
    valid_location(current) && valid_location(saved) && path_within(&current.root, &saved.root)
}

/// Borrow the saved shell for this command without rebinding the MCP session.
/// Keep both roots stable during execution and order locks to avoid mutual-resume deadlocks.
pub(super) async fn guarded_shell(
    current: &Session,
    active: &Session,
) -> Result<
    (
        Option<tokio::sync::OwnedMutexGuard<Shell>>,
        tokio::sync::OwnedMutexGuard<Shell>,
    ),
    Value,
> {
    if Arc::ptr_eq(&current.shell, &active.shell) {
        let shell = active.shell.clone().lock_owned().await;
        return if valid_location(&shell) {
            Ok((None, shell))
        } else {
            Err(tool_error(
                "Directory context contains an invalid root or working directory",
            ))
        };
    }
    let (current, saved) = if Arc::as_ptr(&current.shell) < Arc::as_ptr(&active.shell) {
        let current = current.shell.clone().lock_owned().await;
        let saved = active.shell.clone().lock_owned().await;
        (current, saved)
    } else {
        let saved = active.shell.clone().lock_owned().await;
        let current = current.shell.clone().lock_owned().await;
        (current, saved)
    };
    if !resumable(&current, &saved) {
        return Err(tool_error(
            "Saved directory context is outside the current filesystem root",
        ));
    }
    Ok((Some(current), saved))
}

pub(super) fn location(shell: &Shell) -> Value {
    let cwd = if shell.root == "/" {
        shell.cwd.as_str()
    } else {
        shell
            .cwd
            .strip_prefix(&shell.root)
            .filter(|tail| tail.starts_with('/'))
            .unwrap_or("/")
    };
    json!({"root":shell.root,"cwd":cwd})
}
