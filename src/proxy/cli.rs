//! Run an opted-in CLI executable directly with the supplied arguments.

use std::{io, path::Path, process::Stdio, time::Duration};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::Semaphore,
    time::timeout,
};

use super::local::tool_error;
use crate::config::valid_name;

pub(super) const CONCURRENT_COMMANDS: usize = 8;
const OUTPUT_LIMIT: usize = 256 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    #[serde(default)]
    args: Vec<String>,
}

fn executable(program: &Path) -> &str {
    program
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("run")
}

pub(super) fn name(program: &Path) -> &str {
    let executable = executable(program);
    if executable.len() <= 128 && valid_name(executable) {
        executable
    } else {
        "run"
    }
}

pub(super) fn descriptor(program: &Path) -> Value {
    let description = match executable(program) {
        "zrun" => "Execute shell commands efficiently.".to_owned(),
        executable => format!("Run {executable} on the publishing host."),
    };
    json!({
        "name": name(program),
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": {"args": {"type": "array", "items": {"type": "string"}}},
            "additionalProperties": false
        }
    })
}

pub(super) async fn call(
    program: &Path,
    cwd: &Path,
    permits: &Semaphore,
    arguments: &Value,
) -> Result<Value, &'static str> {
    let arguments =
        Arguments::deserialize(arguments).map_err(|_| "expected an array of string arguments")?;
    let Ok(_permit) = permits.try_acquire() else {
        return Ok(tool_error("Too many commands are running"));
    };
    Ok(
        match timeout(COMMAND_TIMEOUT, run(program, cwd, &arguments.args)).await {
            Ok(Ok(result)) => result,
            Ok(Err(error)) => tool_error(format!("{}: {error}", executable(program))),
            Err(_) => tool_error(format!(
                "{}: command timed out after 60 seconds",
                executable(program)
            )),
        },
    )
}

async fn run(program: &Path, cwd: &Path, args: &[String]) -> io::Result<Value> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    #[cfg(unix)]
    let mut group = ProcessGroup(child.id());
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let (stdout, stderr) = tokio::try_join!(capture(stdout), capture(stderr))?;
    let status = child.wait().await?;
    #[cfg(unix)]
    {
        group.0 = None;
    }
    let text = format!("Exit status: {status}\n\nstdout:\n{stdout}\n\nstderr:\n{stderr}");
    Ok(json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": {"exitCode": status.code(), "stdout": stdout, "stderr": stderr},
        "isError": !status.success()
    }))
}

async fn capture(output: impl AsyncRead + Unpin) -> io::Result<String> {
    let mut bytes = Vec::new();
    output
        .take((OUTPUT_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > OUTPUT_LIMIT {
        return Err(io::Error::other("output exceeds 256 KiB per stream"));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(unix)]
pub(super) struct ProcessGroup(pub(super) Option<u32>);

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            // SAFETY: the child started its own process group whose ID is its PID.
            unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
        }
    }
}
