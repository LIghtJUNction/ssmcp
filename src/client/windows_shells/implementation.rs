//! Windows-only execution of two fixed inbox utilities. The owner explicitly
//! publisher protocol is authenticated by the native relay.
use std::{
    ffi::{OsStr, OsString, c_void},
    fs::{File, OpenOptions},
    io,
    mem::{size_of, zeroed},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use windows_sys::Win32::{
    Foundation::{
        DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_BROKEN_PIPE, ERROR_NO_DATA, GENERIC_READ,
        HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsValidSid,
        TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenElevation,
        TokenIntegrityLevel, TokenSessionId, TokenUIAccess,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_EXECUTE, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, OPEN_EXISTING,
        ReadFile,
    },
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
        },
        Pipes::{CreatePipe, PeekNamedPipe},
        SystemInformation::GetSystemDirectoryW,
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
            GetExitCodeProcess, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
            OpenProcessToken, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread,
            STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
            WaitForSingleObject,
        },
    },
};

use super::Shell;

const OUTPUT_LIMIT: usize = 256 * 1024;
const MEDIUM_INTEGRITY: u32 = 0x2000;

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "requires a standard interactive Windows publisher and trusted system executable",
    )
}

fn ok(success: i32) -> io::Result<()> {
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Transfer ownership of a newly created Win32 handle into Rust.
fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: all callers pass the newly returned unique, validated handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn token_value(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS) -> io::Result<u32> {
    let mut value = 0u32;
    let mut length = 0u32;
    // SAFETY: output pointers are live for the exact DWORD-sized output.
    ok(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            (&mut value as *mut u32).cast(),
            size_of::<u32>() as u32,
            &mut length,
        )
    })?;
    if length != size_of::<u32>() as u32 {
        return Err(denied());
    }
    Ok(value)
}

fn permits_token(elevated: u32, session: u32, ui_access: u32, integrity: u32) -> bool {
    elevated == 0 && session != 0 && ui_access == 0 && integrity == MEDIUM_INTEGRITY
}

fn standard_publisher() -> io::Result<()> {
    let mut raw = null_mut();
    // SAFETY: the current process pseudo-handle is valid and the out-parameter is live.
    ok(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) })?;
    let token = owned(raw)?;
    let elevated = token_value(&token, TokenElevation)?;
    let session = token_value(&token, TokenSessionId)?;
    let ui_access = token_value(&token, TokenUIAccess)?;
    let mut length = 0;
    // SAFETY: the documented size query uses no output buffer.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            null_mut(),
            0,
            &mut length,
        )
    };
    if length < size_of::<TOKEN_MANDATORY_LABEL>() as u32 || length > 4096 {
        return Err(denied());
    }
    let mut buffer = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
    // SAFETY: the naturally aligned storage has at least length bytes.
    ok(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            buffer.as_mut_ptr().cast(),
            length,
            &mut length,
        )
    })?;
    // SAFETY: a successful TokenIntegrityLevel query returned a label and its
    // in-buffer SID; the pointer stays valid while buffer is retained.
    let level = unsafe {
        let sid = (*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        if sid.is_null() || IsValidSid(sid) == 0 {
            return Err(denied());
        }
        let count = *GetSidSubAuthorityCount(sid);
        if count != 1 {
            return Err(denied());
        }
        *GetSidSubAuthority(sid, 0)
    };
    if !permits_token(elevated, session, ui_access, level) {
        return Err(denied());
    }
    Ok(())
}

fn pin(path: &Path, directory: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | if directory { 0 } else { FILE_EXECUTE })
        // Do not permit replacement, rename, or a conflicting write while the
        // executable and its System32 path components are pinned.
        .share_mode(FILE_SHARE_READ)
        .custom_flags(
            FILE_FLAG_OPEN_REPARSE_POINT
                | if directory {
                    FILE_FLAG_BACKUP_SEMANTICS
                } else {
                    0
                },
        )
        .open(path)?;
    let metadata = file.metadata()?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || directory != metadata.is_dir()
        || (!directory && !metadata.is_file())
    {
        return Err(denied());
    }
    Ok(file)
}

pub(crate) struct SystemShell {
    system: PathBuf,
    program: PathBuf,
    _pins: Vec<File>,
}

impl SystemShell {
    pub(crate) fn program(&self) -> &Path {
        &self.program
    }
}

pub(crate) fn system_shell(shell: Shell) -> io::Result<SystemShell> {
    standard_publisher()?;
    let mut wide = vec![0u16; 32768];
    // SAFETY: the wide buffer is writable for initialized storage of this length.
    let n = unsafe { GetSystemDirectoryW(wide.as_mut_ptr(), wide.len() as u32) } as usize;
    if n == 0 || n >= wide.len() {
        return Err(denied());
    }
    let system = PathBuf::from(OsString::from_wide(&wide[..n]));
    // Reject UNC paths, DOS devices, normalization surprises and non-native
    // Windows system directories. No environment variable is used to locate it.
    let mut parts = system.components();
    if !matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || !matches!(parts.next(), Some(Component::RootDir))
        || !parts.all(|part| matches!(part, Component::Normal(_)))
        || !system
            .file_name()
            .is_some_and(|part| part.eq_ignore_ascii_case("System32"))
    {
        return Err(denied());
    }
    let windows = system.parent().ok_or_else(denied)?;
    let mut pins = vec![pin(windows, true)?, pin(&system, true)?];
    let program = match shell {
        Shell::Cmd => system.join("cmd.exe"),
        Shell::PowerShell => {
            let base = system.join("WindowsPowerShell");
            let version = base.join("v1.0");
            pins.push(pin(&base, true)?);
            pins.push(pin(&version, true)?);
            version.join("powershell.exe")
        }
    };
    pins.push(pin(&program, false)?);
    Ok(SystemShell {
        system,
        program,
        _pins: pins,
    })
}

pub(super) fn check(shell: Shell) -> io::Result<()> {
    let _shell = system_shell(shell)?;
    let _job = Job::new()?;
    Ok(())
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut units = value.encode_wide().collect::<Vec<_>>();
    if units.contains(&0) {
        return Err(io::Error::other("NUL in Windows process argument"));
    }
    units.push(0);
    Ok(units)
}

fn quoted(command: &mut Vec<u16>, value: &OsStr) -> io::Result<()> {
    if !command.is_empty() {
        command.push(b' ' as u16);
    }
    let slash = b'\\' as u16;
    let quote = b'"' as u16;
    command.push(quote);
    let mut slashes = 0usize;
    for unit in value.encode_wide() {
        if unit == 0 {
            return Err(io::Error::other("NUL in Windows process argument"));
        }
        if unit == slash {
            slashes += 1;
        } else {
            command.extend(std::iter::repeat_n(
                slash,
                if unit == quote {
                    2 * slashes + 1
                } else {
                    slashes
                },
            ));
            command.push(unit);
            slashes = 0;
        }
    }
    command.extend(std::iter::repeat_n(slash, 2 * slashes));
    command.push(quote);
    Ok(())
}

fn command_line(shell: Shell, program: &Path, args: &[String]) -> io::Result<Vec<u16>> {
    if args.is_empty()
        || args.len() > 64
        || args
            .iter()
            .map(String::len)
            .try_fold(0usize, usize::checked_add)
            .is_none_or(|n| n > 8192)
    {
        return Err(io::Error::other(
            "expected 1 to 64 Windows shell arguments (8 KiB maximum)",
        ));
    }
    let mut command = Vec::new();
    quoted(&mut command, program.as_os_str())?;
    // cmd.exe has its own /s /c argument parser, unlike CommandLineToArgvW.
    // Require exactly one command string; this also avoids accidental sessions
    // and autorun. Quotes in that script are intentionally for CMD to parse.
    match shell {
        Shell::Cmd => {
            if args.len() != 2
                || !args[0].eq_ignore_ascii_case("/c")
                || args[1].is_empty()
                || args[1].contains(['\0', '\r', '\n'])
            {
                return Err(io::Error::other("CMD requires exactly [\"/c\", command]"));
            }
            command.extend(" /D /S /C \"".encode_utf16());
            command.extend(args[1].encode_utf16());
            command.push(b'"' as u16);
        }
        Shell::PowerShell => {
            if args.len() != 2 || !args[0].eq_ignore_ascii_case("-Command") || args[1].is_empty() {
                return Err(io::Error::other(
                    "PowerShell requires exactly [\"-Command\", script]",
                ));
            }
            command.extend(" -NoLogo -NoProfile -NonInteractive -Command ".encode_utf16());
            // Windows PowerShell joins supplied argv into a single command;
            // quote only one original script argument, not a caller's switch list.
            command.pop(); // quoted() supplies its own separator
            quoted(&mut command, OsStr::new(&args[1]))?;
        }
    }
    command.push(0);
    Ok(command)
}

fn child_environment(system: &Path) -> Vec<u16> {
    let windows = system.parent().expect("checked system path");
    let mut data = Vec::new();
    // No publisher tokens, arbitrary PATH, profile, or process environment.
    let comspec = system.join("cmd.exe");
    for (key, value) in [
        ("ComSpec", comspec.as_path()),
        ("Path", system),
        ("SystemRoot", windows),
        ("WINDIR", windows),
    ] {
        data.extend(key.encode_utf16());
        data.push(b'=' as u16);
        data.extend(value.as_os_str().encode_wide());
        data.push(0);
    }
    data.push(0);
    data
}

struct Job(OwnedHandle);

impl Job {
    fn new() -> io::Result<Self> {
        // SAFETY: a null descriptor/name creates an unnamed non-inheritable job.
        let job = owned(unsafe { CreateJobObjectW(null(), null()) })?;
        // SAFETY: all-zero is valid initialization for optional limit fields.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        info.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        info.BasicLimitInformation.ActiveProcessLimit = 32;
        // SAFETY: valid job and correctly sized structure.
        ok(unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        })?;
        Ok(Self(job))
    }

    fn finish(&self) -> io::Result<()> {
        // SAFETY: unique, live job. Stop all remaining descendants before returning.
        ok(unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) })
    }
}

struct Attributes {
    _storage: Vec<usize>,
    pointer: LPPROC_THREAD_ATTRIBUTE_LIST,
}

impl Attributes {
    fn new(handles: &mut [HANDLE]) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: documented allocation-size query.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        if size == 0 || size > 32 * 1024 {
            return Err(io::Error::other("cannot bound Windows startup attributes"));
        }
        let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
        let pointer = storage.as_mut_ptr().cast();
        // SAFETY: the aligned allocation has at least the requested byte count.
        ok(unsafe { InitializeProcThreadAttributeList(pointer, 1, 0, &mut size) })?;
        let attrs = Self {
            _storage: storage,
            pointer,
        };
        // SAFETY: caller retains the inheritable child handles and array through spawn.
        ok(unsafe {
            UpdateProcThreadAttribute(
                pointer,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_mut_ptr().cast(),
                std::mem::size_of_val(handles),
                null_mut(),
                null(),
            )
        })?;
        Ok(attrs)
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: this list was initialized once; its allocation is still alive.
        unsafe { DeleteProcThreadAttributeList(self.pointer) };
    }
}

fn inherit(source: &OwnedHandle) -> io::Result<OwnedHandle> {
    let mut target = null_mut();
    // SAFETY: source is live; duplicate remains private until passed in the explicit child handle list.
    ok(unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            source.as_raw_handle(),
            GetCurrentProcess(),
            &mut target,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    })?;
    owned(target)
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut read = null_mut();
    let mut write = null_mut();
    // SAFETY: both output handles are separate live stack slots.
    ok(unsafe { CreatePipe(&mut read, &mut write, null(), 0) })?;
    Ok((owned(read)?, owned(write)?))
}

struct Child {
    process: OwnedHandle,
    job: Job,
    stdout: OwnedHandle,
    stderr: OwnedHandle,
}

fn start(shell: Shell, pinned: &SystemShell, args: &[String]) -> io::Result<Child> {
    let command = &mut command_line(shell, &pinned.program, args)?;
    let executable = wide(pinned.program.as_os_str())?;
    let directory = wide(pinned.system.as_os_str())?;
    let environment = child_environment(&pinned.system);
    let job = Job::new()?;
    let (stdout, output) = pipe()?;
    let (stderr, errors) = pipe()?;
    // SAFETY: the constant Win32 NUL device name is NUL terminated. No open path
    // is selected by the caller; detached commands fall closed to no stdin.
    let input = owned(unsafe {
        CreateFileW(
            [b'N' as u16, b'U' as u16, b'L' as u16, 0].as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        )
    })?;
    let outs = inherit(&output)?;
    let errs = inherit(&errors)?;
    let ins = inherit(&input)?;
    let mut child_handles = [
        ins.as_raw_handle(),
        outs.as_raw_handle(),
        errs.as_raw_handle(),
    ];
    let attributes = Attributes::new(&mut child_handles)?;
    // SAFETY: zero is valid for the optional startup fields.
    let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = child_handles[0];
    startup.StartupInfo.hStdOutput = child_handles[1];
    startup.StartupInfo.hStdError = child_handles[2];
    startup.lpAttributeList = attributes.pointer;
    // SAFETY: successful CreateProcessW initializes both handles in this structure.
    let mut process: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: all buffers and explicitly listed child handles live through this call.
    // The child begins suspended and runs no code before job assignment succeeds.
    ok(unsafe {
        CreateProcessW(
            executable.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_SUSPENDED
                | CREATE_NO_WINDOW
                | CREATE_UNICODE_ENVIRONMENT
                | EXTENDED_STARTUPINFO_PRESENT,
            environment.as_ptr().cast::<c_void>(),
            directory.as_ptr(),
            &startup.StartupInfo,
            &mut process,
        )
    })?;
    let process_handle = owned(process.hProcess)?;
    let thread = owned(process.hThread)?;
    // SAFETY: process and job handles are live; no breakaway is granted.
    if let Err(error) = ok(unsafe {
        AssignProcessToJobObject(job.0.as_raw_handle(), process_handle.as_raw_handle())
    }) {
        // SAFETY: a process which failed job assignment is still suspended.
        unsafe { TerminateProcess(process_handle.as_raw_handle(), 1) };
        return Err(error);
    }
    // SAFETY: validated child thread is suspended in a kill-on-close job.
    if unsafe { ResumeThread(thread.as_raw_handle()) } != 1 {
        return Err(io::Error::other("cannot resume confined Windows shell"));
    }
    Ok(Child {
        process: process_handle,
        job,
        stdout,
        stderr,
    })
}

fn capture(pipe: &OwnedHandle, out: &mut Vec<u8>) -> io::Result<bool> {
    let mut available = 0;
    // SAFETY: only the available-byte counter is written.
    let peek = unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut available,
            null_mut(),
        )
    };
    if peek == 0 {
        let error = io::Error::last_os_error();
        if [ERROR_BROKEN_PIPE as i32, ERROR_NO_DATA as i32]
            .contains(&error.raw_os_error().unwrap_or(0))
        {
            return Ok(false);
        }
        return Err(error);
    }
    if available == 0 {
        return Ok(false);
    }
    let mut buf = [0u8; 8192];
    let mut count = 0;
    // SAFETY: read only bytes already available on this sole reader.
    ok(unsafe {
        ReadFile(
            pipe.as_raw_handle(),
            buf.as_mut_ptr(),
            available.min(buf.len() as u32),
            &mut count,
            null_mut(),
        )
    })?;
    if out.len().saturating_add(count as usize) > OUTPUT_LIMIT {
        return Err(io::Error::other(
            "Windows shell output exceeded 256 KiB per stream",
        ));
    }
    out.extend_from_slice(&buf[..count as usize]);
    Ok(count != 0)
}

pub(super) async fn run(shell: Shell, args: &[String], deadline: Duration) -> io::Result<Value> {
    let until = Instant::now() + deadline;
    #[cfg(test)]
    let trace = std::env::var_os("SSMCP_WINDOWS_SMOKE_TRACE").is_some();
    #[cfg(test)]
    if trace {
        eprintln!("diag {shell:?}: resolving pinned executable");
    }
    let pinned = system_shell(shell)?;
    #[cfg(test)]
    if trace {
        eprintln!(
            "diag {shell:?}: starting pinned executable at {:?}",
            Instant::now() + deadline - until
        );
    }
    let Child {
        process,
        job,
        stdout,
        stderr,
    } = start(shell, &pinned, args)?;
    #[cfg(test)]
    if trace {
        eprintln!(
            "diag {shell:?}: resumed, reader pending, elapsed {:?}",
            Instant::now() + deadline - until
        );
    }
    // A synchronous Win32 pipe call can block within the kernel. Keep the
    // sole kill-on-close job handle in this async request, not in the blocking
    // reader, so a deadline or cancellation still kills every writer and
    // can unblock the reader. No child ever inherits that handle.
    let reader = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        if trace {
            eprintln!("diag {shell:?}: reader entered");
        }
        let captured = wait_output(process, stdout, stderr, until);
        #[cfg(test)]
        if trace {
            eprintln!(
                "diag {shell:?}: reader result {:?}",
                captured
                    .as_ref()
                    .map(|(code, out, err)| (*code, out.len(), err.len()))
            );
        }
        captured
    });
    let captured = tokio::time::timeout(until.saturating_duration_since(Instant::now()), reader)
        .await
        .map_err(|_| io::Error::other("Windows shell timed out"))?
        .map_err(io::Error::other)??;
    job.finish()?;
    let (code, stdout, stderr) = captured;
    let stdout = String::from_utf8_lossy(&stdout).into_owned();
    let stderr = String::from_utf8_lossy(&stderr).into_owned();
    let text = format!("Exit status: {code}\n\nstdout:\n{stdout}\n\nstderr:\n{stderr}");
    Ok(json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": {"exitCode": code, "stdout": stdout, "stderr": stderr},
        "isError": code != 0
    }))
}

fn wait_output(
    process: OwnedHandle,
    stdout: OwnedHandle,
    stderr: OwnedHandle,
    until: Instant,
) -> io::Result<(u32, Vec<u8>, Vec<u8>)> {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    #[cfg(test)]
    let mut first = std::env::var_os("SSMCP_WINDOWS_SMOKE_TRACE").is_some();
    loop {
        if Instant::now() >= until {
            return Err(io::Error::other("Windows shell timed out"));
        }
        #[cfg(test)]
        if first {
            eprintln!("diag: entering first pipe poll");
        }
        let progress = capture(&stdout, &mut out)? | capture(&stderr, &mut errors)?;
        #[cfg(test)]
        if first {
            eprintln!("diag: first pipe poll returned ({progress})");
            first = false;
        }
        // SAFETY: the live process handle is polled with zero wait.
        match unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => {
                let mut code = 1u32;
                // SAFETY: validated process handle and stack output.
                ok(unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) })?;
                while capture(&stdout, &mut out)? | capture(&stderr, &mut errors)? {
                    if Instant::now() >= until {
                        return Err(io::Error::other("Windows shell timed out draining output"));
                    }
                }
                return Ok((code, out, errors));
            }
            WAIT_TIMEOUT => {}
            _ => return Err(io::Error::last_os_error()),
        }
        if !progress {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::Semaphore;

    #[test]
    fn rejects_elevated_system_and_uiaccess_tokens() {
        assert!(permits_token(0, 1, 0, 0x2000));
        for (elevated, session, ui_access, level) in [
            (1, 1, 0, 0x2000),
            (0, 0, 0, 0x2000),
            (0, 1, 1, 0x2000),
            (0, 1, 0, 0x3000),
            (0, 1, 0, 0x4000),
            (0, 1, 0, 0x1000),
        ] {
            assert!(!permits_token(elevated, session, ui_access, level));
        }
    }

    #[test]
    fn forbids_alternate_launch_forms() {
        let exe = Path::new(r"C:\Windows\System32\cmd.exe");
        assert!(command_line(Shell::Cmd, exe, &["/C".into(), "echo ready".into()]).is_ok());
        assert!(command_line(Shell::Cmd, exe, &["/K".into(), "echo ready".into()]).is_err());
        assert!(command_line(Shell::Cmd, exe, &["/C".into(), "x\0y".into()]).is_err());
        assert!(
            command_line(
                Shell::PowerShell,
                exe,
                &["-File".into(), "script.ps1".into()]
            )
            .is_err()
        );
        assert!(
            command_line(
                Shell::PowerShell,
                exe,
                &["-Command".into(), "Write-Output 'ready'".into()]
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn candidate_mount_denies_direct_native_reads_and_legacy_exec() {
        if standard_publisher().is_err() {
            return;
        }
        let mount = crate::config::native::NativeMount::open_windows_shell(Shell::Cmd).unwrap();
        let stat = mount.info("").unwrap();
        assert_eq!(stat.mode(), 0o100);
        assert!(!stat.exportable);
        assert!(mount.read("").is_err());
        assert_eq!(
            mount
                .execute(
                    "",
                    &json!({"args": ["/c", "echo ready"]}),
                    &Semaphore::new(1)
                )
                .await
                .unwrap_err()
                .to_string(),
            super::super::OWNER_EXEC_REQUIRED
        );
    }

    #[tokio::test]
    async fn actual_windows_shell_deadline_ends_a_sleep() {
        if standard_publisher().is_err() {
            return;
        }
        let started = Instant::now();
        let args = ["-Command".to_owned(), "Start-Sleep -Seconds 30".to_owned()];
        let failure = run(Shell::PowerShell, &args, Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(failure.to_string().contains("timed out"));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn actual_windows_shell_respects_the_interactive_token() {
        if standard_publisher().is_err() {
            assert!(
                std::env::var_os("SSMCP_REQUIRE_WINDOWS_SHELL_SMOKE").is_none(),
                "Windows shell runtime smoke requires a standard interactive process"
            );
            assert_eq!(
                super::super::capabilities(),
                json!({"cmd": false, "powershell": false})
            );
            return;
        }
        let diagnostic = std::env::var_os("SSMCP_WINDOWS_SMOKE_TRACE").is_some();
        let deadline = Duration::from_secs(if diagnostic { 25 } else { 5 });
        let mut failures = Vec::new();
        for (shell, args) in [
            (Shell::Cmd, ["/C", "echo SSMCP-WIN-READY"]),
            (
                Shell::PowerShell,
                ["-Command", "Write-Output 'SSMCP-WIN-READY'"],
            ),
        ] {
            let args = args.map(str::to_owned);
            match run(shell, &args, deadline).await {
                Ok(result)
                    if result["isError"] == false
                        && result["structuredContent"]["stdout"]
                            .as_str()
                            .is_some_and(|out| out.trim() == "SSMCP-WIN-READY") =>
                {
                    eprintln!("{shell:?}: verified exact smoke stdout")
                }
                Ok(result) => failures.push(format!("{shell:?}: unexpected result {result}")),
                Err(error) => failures.push(format!("{shell:?}: {error}")),
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("; "));
    }
}
