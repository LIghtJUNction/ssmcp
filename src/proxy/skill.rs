//! Read text from a skill directory that the publisher explicitly mounted.

use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
    path::{Component, Path},
};

use serde::Deserialize;
use serde_json::{Value, json};

use super::local::tool_error;

const FILE_LIMIT: usize = 256 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    path: Option<String>,
}

pub(super) fn descriptor() -> Value {
    json!({
        "name": "read",
        "description": "Read SKILL.md or a text file inside this skill directory.",
        "inputSchema": {
            "type": "object",
            "properties": {"path": {"type": "string", "default": "SKILL.md"}},
            "additionalProperties": false
        }
    })
}

pub(super) async fn call(directory: &Path, arguments: &Value) -> Result<Value, &'static str> {
    let arguments = Arguments::deserialize(arguments).map_err(|_| "expected a relative path")?;
    let path = arguments.path.unwrap_or_else(|| "SKILL.md".to_owned());
    let checked = Path::new(&path);
    if path.is_empty()
        || !checked
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err("path must be relative to the skill directory");
    }
    let directory = directory.to_owned();
    Ok(
        match tokio::task::spawn_blocking(move || read_text(&directory, Path::new(&path))).await {
            Ok(Ok(text)) => json!({"content": [{"type": "text", "text": text}]}),
            Ok(Err(error)) => tool_error(error.to_string()),
            Err(_) => tool_error("Could not read the skill file"),
        },
    )
}

fn read_text(directory: &Path, relative: &Path) -> io::Result<String> {
    let root = directory.canonicalize()?;
    let path = root.join(relative).canonicalize()?;
    if !path.starts_with(&root) || !fs::metadata(&path)?.is_file() {
        return Err(io::Error::other(
            "path must point to a regular file in the skill directory",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut text = String::new();
    options
        .open(path)?
        .take((FILE_LIMIT + 1) as u64)
        .read_to_string(&mut text)?;
    if text.len() > FILE_LIMIT {
        return Err(io::Error::other("skill file exceeds 256 KiB"));
    }
    Ok(text)
}
