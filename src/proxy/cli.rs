//! Execute native file capabilities with bounded output and process lifetime.
pub(super) const CONCURRENT_COMMANDS: usize = 32;

#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) use execute::{call_fixed, call_handle};
#[cfg(windows)]
pub(crate) use execute::{call_path, decode_process_output};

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

#[cfg(any(target_os = "linux", target_os = "android", windows))]
mod execute {
    #[cfg(unix)]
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
    #[cfg(any(target_os = "linux", target_os = "android"))]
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
            call_command(command, "fixed executable", false, permits, &json!({})),
        )
        .await
        .map_err(|_| "fixed command timed out")?;
        drop(program);
        result
    }

    #[cfg(windows)]
    struct TempBatch(Option<std::path::PathBuf>);

    #[cfg(windows)]
    impl Drop for TempBatch {
        fn drop(&mut self) {
            if let Some(path) = self.0.take() {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    #[cfg(windows)]
    fn windows_shell_kind(program: &std::path::Path) -> Option<&'static str> {
        let stem = program.file_stem()?.to_str()?;
        if stem.eq_ignore_ascii_case("cmd") {
            Some("cmd")
        } else if stem.eq_ignore_ascii_case("powershell") || stem.eq_ignore_ascii_case("pwsh") {
            Some("powershell")
        } else {
            None
        }
    }

    #[cfg(windows)]
    pub(crate) async fn call_path(
        program: std::path::PathBuf,
        cwd: std::path::PathBuf,
        permits: &Semaphore,
        arguments: &Value,
    ) -> Result<Value, &'static str> {
        let mut parsed = Arguments::deserialize(arguments)
            .map_err(|_| "expected args: string[] and optional stdin: string")?;
        let mut command = Command::new(&program);
        command.current_dir(cwd);
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut _temp_batch = TempBatch(None);

        // Translate POSIX-style `["-c", script]` (emitted by `interpreter` and `exec PATH -- SCRIPT`)
        // for native Windows shells so agents can use `/cmd` and `/powershell` seamlessly.
        if parsed.args.len() == 2 && parsed.args[0] == "-c" {
            match windows_shell_kind(&program) {
                Some("cmd") => {
                    let script = std::mem::take(&mut parsed.args[1]);
                    parsed.args.clear();
                    if script.contains('\0') {
                        return Ok(tool_error("mounted executable: NUL in Windows command"));
                    }
                    if script.contains(['\r', '\n']) {
                        let Ok(random) =
                            ring::rand::generate::<[u8; 8]>(&ring::rand::SystemRandom::new())
                        else {
                            return Ok(tool_error(
                                "mounted executable: failed to allocate temp script",
                            ));
                        };
                        let batch_path = std::env::temp_dir().join(format!(
                            "ssmcp-cmd-{}.cmd",
                            data_encoding::HEXLOWER.encode(&random.expose())
                        ));
                        let mut crlf = String::from("@echo off\r\n");
                        for line in script.split('\n') {
                            crlf.push_str(line.trim_end_matches('\r'));
                            crlf.push_str("\r\n");
                        }
                        if let Err(err) = std::fs::write(&batch_path, crlf.as_bytes()) {
                            return Ok(tool_error(format!("mounted executable: {err}")));
                        }
                        command.args(["/D", "/C"]);
                        command.arg(&batch_path);
                        _temp_batch.0 = Some(batch_path);
                    } else {
                        // Use raw_arg so cmd.exe's /S /C quote rules preserve pipes, &&, and inner quotes.
                        command.raw_arg(format!("/D /S /C \"{script}\""));
                    }
                }
                Some("powershell") => {
                    let script = std::mem::take(&mut parsed.args[1]);
                    parsed.args = vec![
                        "-NoLogo".into(),
                        "-NoProfile".into(),
                        "-NonInteractive".into(),
                        "-Command".into(),
                        script,
                    ];
                }
                _ => {}
            }
        }
        call_parsed(command, "mounted executable", true, permits, parsed).await
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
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
        let result = call_command(command, "mounted executable", true, permits, arguments).await;
        drop((program, cwd));
        result
    }

    #[cfg(not(windows))]
    async fn call_command(
        command: Command,
        label: &str,
        mounted: bool,
        permits: &Semaphore,
        arguments: &Value,
    ) -> Result<Value, &'static str> {
        let arguments = Arguments::deserialize(arguments)
            .map_err(|_| "expected args: string[] and optional stdin: string")?;
        call_parsed(command, label, mounted, permits, arguments).await
    }

    async fn call_parsed(
        command: Command,
        label: &str,
        mounted: bool,
        permits: &Semaphore,
        arguments: Arguments,
    ) -> Result<Value, &'static str> {
        let Ok(_permit) = permits.try_acquire() else {
            return Ok(tool_error("Too many commands are running"));
        };
        Ok(
            match timeout(COMMAND_TIMEOUT, run(command, arguments, mounted)).await {
                Ok(Ok(result)) => result,
                Ok(Err(error)) => tool_error(format!("{label}: {error}")),
                Err(_) => tool_error(format!("{label}: command timed out after 60 seconds")),
            },
        )
    }

    async fn run(mut command: Command, arguments: Arguments, _mounted: bool) -> io::Result<Value> {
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
        #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
        let launch = crate::client::android::shell::prepare(&mut command, _mounted)?;
        // A diagnostic is available only for an Android module command with
        // an existing sudo policy. It never grants or retries an operation.
        #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
        let sudo_allowed = launch.as_ref().is_some_and(|job| job.sudo_allowed());
        #[cfg(not(any(target_os = "android", all(test, target_os = "linux"))))]
        let sudo_allowed = false;
        let mut child = command.spawn()?;
        #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
        let _broker = launch.map(|job| job.start(child.id().expect("just spawned")));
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
        let (stdout, mut stderr, ()) = tokio::try_join!(capture(stdout), capture(stderr), feed)?;
        let status = child.wait().await?;
        append_permission_hint(sudo_allowed, status.success(), &mut stderr);
        #[cfg(unix)]
        {
            group.0 = None;
        }
        let marker = |truncated| {
            if truncated {
                " (truncated to 256 KiB)"
            } else {
                ""
            }
        };
        let text = format!(
            "Exit status: {status}\n\nstdout{}:\n{}\n\nstderr{}:\n{}",
            marker(stdout.truncated),
            stdout.text,
            marker(stderr.truncated),
            stderr.text
        );
        let mut result = json!({
            "content": [{"type": "text", "text": text}],
            "structuredContent": {"exitCode": status.code(), "stdout": stdout.text, "stderr": stderr.text},
            "isError": !status.success()
        });
        // Keep ordinary command responses compatible with existing consumers.
        if stdout.truncated {
            result["structuredContent"]["stdoutTruncated"] = json!(true);
        }
        if stderr.truncated {
            result["structuredContent"]["stderrTruncated"] = json!(true);
        }
        Ok(result)
    }

    struct Captured {
        text: String,
        truncated: bool,
    }

    // This is a display-only diagnostic, never an authorization decision.
    // Do not change the original exit status, successful commands, or policy
    // denials. Keep the hint in stderr so older relays preserve it unchanged.
    const SUDO_HINT: &str = "SSMCP: command ran without root privileges. If administrative access is required, use sudo or su for the specific command, subject to the device's approval policy.";

    fn append_permission_hint(sudo_allowed: bool, success: bool, stderr: &mut Captured) {
        if !sudo_allowed || success || stderr.truncated {
            return;
        }
        let reported = stderr.text.to_ascii_lowercase();
        // A sudo/su rejection itself is not a request to retry with sudo.
        if reported.lines().any(|line| {
            let trimmed = line.trim_start();
            trimmed.starts_with("sudo:") || trimmed.starts_with("su:")
        }) {
            return;
        }
        let denied = reported.lines().any(|line| {
            line.trim_end().ends_with(": permission denied")
                || line.trim_end().ends_with(": operation not permitted")
                || line.trim_end() == "permission denied"
                || line.trim_end() == "operation not permitted"
        });
        if denied && stderr.text.len() + SUDO_HINT.len() + 2 <= OUTPUT_LIMIT {
            if !stderr.text.ends_with('\n') {
                stderr.text.push('\n');
            }
            stderr.text.push_str(SUDO_HINT);
            stderr.text.push('\n');
        }
    }

    #[cfg(windows)]
    fn decode_windows_codepage(codepage: u32, bytes: &[u8]) -> Option<String> {
        use windows_sys::Win32::Globalization::{MB_ERR_INVALID_CHARS, MultiByteToWideChar};
        let len = i32::try_from(bytes.len()).ok()?;
        if len == 0 {
            return Some(String::new());
        }
        // SAFETY: bytes is valid for len bytes; passing null/0 queries required UTF-16 length.
        let needed = unsafe {
            MultiByteToWideChar(
                codepage,
                MB_ERR_INVALID_CHARS,
                bytes.as_ptr(),
                len,
                std::ptr::null_mut(),
                0,
            )
        };
        if needed <= 0 {
            return None;
        }
        let mut wide = vec![0u16; needed as usize];
        // SAFETY: wide has space for `needed` u16 units.
        let written = unsafe {
            MultiByteToWideChar(
                codepage,
                MB_ERR_INVALID_CHARS,
                bytes.as_ptr(),
                len,
                wide.as_mut_ptr(),
                needed,
            )
        };
        if written <= 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&wide[..written as usize]))
    }

    pub(crate) fn decode_process_output(bytes: &[u8]) -> String {
        if let Ok(text) = std::str::from_utf8(bytes) {
            return text.to_owned();
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::Globalization::{CP_ACP, CP_OEMCP};
            if let Some(text) = decode_windows_codepage(CP_OEMCP, bytes)
                .or_else(|| decode_windows_codepage(CP_ACP, bytes))
            {
                return text;
            }
        }
        String::from_utf8_lossy(bytes).into_owned()
    }

    async fn capture(mut output: impl AsyncRead + Unpin) -> io::Result<Captured> {
        let mut bytes = Vec::new();
        let mut truncated = false;
        let mut chunk = [0; 8192];
        loop {
            let count = output.read(&mut chunk).await?;
            if count == 0 {
                break;
            }
            let retained = count.min(OUTPUT_LIMIT - bytes.len());
            bytes.extend_from_slice(&chunk[..retained]);
            truncated |= retained < count;
        }
        // Drain excess bytes without retaining them so output limits do not
        // replace the process's real exit status with an output error.
        let mut text = decode_process_output(&bytes);
        while text.len() > OUTPUT_LIMIT {
            text.pop();
            truncated = true;
        }
        Ok(Captured { text, truncated })
    }

    #[cfg(all(test, target_os = "linux"))]
    mod tests {
        use super::*;

        #[test]
        fn permission_hint_only_for_failed_eligible_module_commands() {
            for (allowed, success, truncated, message, expected) in [
                (true, false, false, "ls: /data: Permission denied\n", true),
                (true, false, false, "rm: x: Operation not permitted", true),
                (false, false, false, "Permission denied", false),
                (true, true, false, "Permission denied", false),
                (true, false, true, "Permission denied", false),
                (true, false, false, "sudo: approval denied\n", false),
                (
                    true,
                    false,
                    false,
                    "sudo: command: Permission denied\n",
                    false,
                ),
                (true, false, false, "MCP mount policy rejected", false),
                (true, false, false, "file not found", false),
            ] {
                let mut captured = Captured {
                    text: message.into(),
                    truncated,
                };
                append_permission_hint(allowed, success, &mut captured);
                assert_eq!(captured.text.contains(SUDO_HINT), expected, "{message}");
                assert!(captured.text.starts_with(message));
                if !expected {
                    assert_eq!(captured.text, message);
                }
            }
            let mut captured = Captured {
                text: format!("{}: Permission denied", "a".repeat(OUTPUT_LIMIT - 19)),
                truncated: false,
            };
            let length = captured.text.len();
            append_permission_hint(true, false, &mut captured);
            assert_eq!(captured.text.len(), length);
        }

        #[tokio::test]
        async fn bounded_output_keeps_exit_status_and_text_indicators() {
            for (stdout_size, stderr_size, code) in [
                (32, 32, 0),
                (OUTPUT_LIMIT, OUTPUT_LIMIT, 7),
                (OUTPUT_LIMIT + 1, 32, 0),
                (32, OUTPUT_LIMIT + 1, 7),
                (OUTPUT_LIMIT * 4, OUTPUT_LIMIT * 4, 7),
            ] {
                let result = call_command(
                    Command::new("/bin/sh"),
                    "fixture",
                    false,
                    &Semaphore::new(1),
                    &json!({"args":[
                        "-c",
                        r#"printf '%0*d' "$1" 0; printf '%0*d' "$2" 0 >&2; exit "$3""#,
                        "fixture",
                        stdout_size.to_string(),
                        stderr_size.to_string(),
                        code.to_string(),
                    ]}),
                )
                .await
                .unwrap();
                let data = &result["structuredContent"];
                assert_eq!(data["exitCode"], code);
                assert_eq!(result["isError"], code != 0);
                let text = result["content"][0]["text"].as_str().unwrap();
                for (stream, size) in [("stdout", stdout_size), ("stderr", stderr_size)] {
                    assert_eq!(data[stream], "0".repeat(size.min(OUTPUT_LIMIT)));
                    let truncated = size > OUTPUT_LIMIT;
                    assert_eq!(
                        data[format!("{stream}Truncated")]
                            .as_bool()
                            .unwrap_or(false),
                        truncated
                    );
                    assert_eq!(
                        text.contains(&format!("{stream} (truncated to 256 KiB):")),
                        truncated
                    );
                }
            }
        }
    }
}
