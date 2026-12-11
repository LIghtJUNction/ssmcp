//! Execute native file capabilities with bounded output and process lifetime.
pub(super) const CONCURRENT_COMMANDS: usize = 8;

#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) use execute::{call_fixed, call_handle};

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

#[cfg(any(target_os = "linux", target_os = "android"))]
mod execute {
    use super::ProcessGroup;
    use crate::proxy::local::tool_error;
    use serde::Deserialize;
    use serde_json::{Value, json};
    use std::{io, process::Stdio, time::Duration};
    use tokio::{
        io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
        process::Command,
        sync::Semaphore,
        time::timeout,
    };

    const OUTPUT_LIMIT: usize = 256 * 1024;
    const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Arguments {
        #[serde(default)]
        args: Vec<String>,
        stdin: Option<String>,
    }

    /// No shell expansion, environment, supplied arguments, stdin or working
    /// directory. The caller has verified this exact executable descriptor.
    pub(crate) async fn call_fixed(
        program: std::fs::File,
        permits: &Semaphore,
    ) -> Result<Value, &'static str> {
        use std::os::fd::AsRawFd as _;
        if program.as_raw_fd() < 3 {
            return Err("cannot pin executable handle");
        }
        let mut command = Command::new(format!("/proc/self/fd/{}", program.as_raw_fd()));
        command.current_dir("/").env_clear();
        let result = timeout(
            Duration::from_secs(3),
            call_command(command, "fixed executable", permits, &json!({})),
        )
        .await
        .map_err(|_| "fixed command timed out")?;
        drop(program);
        result
    }

    pub(crate) async fn call_handle(
        program: std::fs::File,
        cwd: std::fs::File,
        permits: &Semaphore,
        arguments: &Value,
    ) -> Result<Value, &'static str> {
        use std::os::fd::{AsRawFd as _, FromRawFd as _};
        // Keep capability handles above stdin/stdout/stderr, even for a daemon
        // launched with one of those descriptors closed.
        let duplicate = |file: std::fs::File| -> io::Result<std::fs::File> {
            if file.as_raw_fd() >= 3 {
                return Ok(file);
            }
            // SAFETY: fcntl duplicates the live descriptor with CLOEXEC set.
            let fd = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: successful F_DUPFD_CLOEXEC returned a new owned descriptor.
            Ok(unsafe { std::fs::File::from_raw_fd(fd) })
        };
        let program = duplicate(program).map_err(|_| "cannot pin executable handle")?;
        let cwd = duplicate(cwd).map_err(|_| "cannot pin working directory handle")?;
        let fd = program.as_raw_fd();
        let mut command = Command::new(format!("/proc/self/fd/{fd}"));
        command.current_dir(format!("/proc/self/fd/{}", cwd.as_raw_fd()));
        // The pinned executable, never its pathname, is used by exec. Scripts need
        // the fd to survive exec so their interpreter can open /proc/self/fd/N.
        // Change CLOEXEC only in the child; concurrent publishers inherit no extra fd.
        // SAFETY: pre_exec uses only fcntl and errno, and fd stays alive through spawn.
        unsafe {
            command.pre_exec(move || {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let result = call_command(command, "mounted executable", permits, arguments).await;
        drop((program, cwd));
        result
    }

    async fn call_command(
        command: Command,
        label: &str,
        permits: &Semaphore,
        arguments: &Value,
    ) -> Result<Value, &'static str> {
        let arguments = Arguments::deserialize(arguments)
            .map_err(|_| "expected args: string[] and optional stdin: string")?;
        let Ok(_permit) = permits.try_acquire() else {
            return Ok(tool_error("Too many commands are running"));
        };
        Ok(
            match timeout(COMMAND_TIMEOUT, run(command, arguments)).await {
                Ok(Ok(result)) => result,
                Ok(Err(error)) => tool_error(format!("{label}: {error}")),
                Err(_) => tool_error(format!("{label}: command timed out after 60 seconds")),
            },
        )
    }

    async fn run(mut command: Command, arguments: Arguments) -> io::Result<Value> {
        command
            .args(arguments.args)
            .stdin(if arguments.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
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
        // Feed stdin concurrently so a child can fill stdout before reading.
        let input = child.stdin.take();
        let feed = async move {
            if let (Some(mut input), Some(text)) = (input, arguments.stdin)
                && let Err(err) = input.write_all(text.as_bytes()).await
                && err.kind() != io::ErrorKind::BrokenPipe
            {
                return Err(err);
            }
            Ok(())
        };
        let (stdout, stderr, ()) = tokio::try_join!(capture(stdout), capture(stderr), feed)?;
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
}
