use super::{Policy, ROOT_PATH, approve, clean_path, ipc};
use crate::Result;
use std::{
    env,
    fs::{self, File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, RawFd},
        unix::{
            fs::{DirBuilderExt, OpenOptionsExt},
            net::UnixDatagram,
            process::ExitStatusExt,
        },
    },
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};
use tokio::{
    process::Command,
    task::{JoinHandle, JoinSet},
};

const SHELL: &str = "/data/local/ssmcp/bin/bash";
const HOME: &str = "/data/local/ssmcp/home";
const TMP: &str = "/data/local/ssmcp/tmp";
const CHANNEL: &str = "SSMCP_SUDO_FD";

pub(crate) struct Launch {
    state: PathBuf,
    server: tokio::net::UnixDatagram,
    child: UnixDatagram,
    sudo_allowed: bool,
}

pub(crate) struct Broker(JoinHandle<()>);
impl Drop for Broker {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) fn prepare(command: &mut Command, interactive: bool) -> io::Result<Option<Launch>> {
    if env::var_os("SSMCP_ANDROID_MODULE").is_none() {
        return Ok(None);
    }
    let state = env::var_os("SSMCP_STATE")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("missing Magisk state"))?;
    let policy = Policy::load(&state).map_err(io::Error::other)?;
    // SAFETY: geteuid has no arguments.
    if unsafe { libc::geteuid() } != 0 {
        return Err(io::Error::other("module supervisor is not root"));
    }
    configure(command, state, &policy, interactive)
}

pub(super) fn configure(
    command: &mut Command,
    state: PathBuf,
    policy: &Policy,
    interactive: bool,
) -> io::Result<Option<Launch>> {
    command
        .env_clear()
        .env("USER", "nobody")
        .env("LOGNAME", "nobody")
        .env("PATH", &policy.path)
        .env("SHELL", SHELL)
        .env("HOME", HOME)
        .env("TMPDIR", TMP)
        .env("TMP", TMP)
        .env("TEMP", TMP)
        .env("XDG_CONFIG_HOME", format!("{HOME}/.config"))
        .env("XDG_CACHE_HOME", format!("{HOME}/.cache"))
        .env("XDG_DATA_HOME", format!("{HOME}/.local/share"))
        .env("XDG_STATE_HOME", format!("{HOME}/.local/state"))
        .env("LANG", "C.UTF-8")
        .env("ANDROID_ROOT", "/system")
        .env("ANDROID_DATA", "/data");
    let mut launch = None;
    let mut channel = None;
    if interactive {
        command.current_dir(HOME);
        let (parent, child) = UnixDatagram::pair()?;
        parent.set_nonblocking(true)?;
        let fd = child.as_raw_fd();
        if fd < 3 {
            return Err(io::Error::other("cannot reserve sudo channel"));
        }
        channel = Some(fd);
        command.env(CHANNEL, fd.to_string());
        launch = Some(Launch {
            state,
            server: tokio::net::UnixDatagram::from_std(parent)?,
            child,
            sudo_allowed: policy.auth != super::Auth::Deny,
        });
    }
    // SAFETY: only async-signal-safe syscalls run between fork and exec.
    // Launch owns the socket until spawn returns.
    unsafe {
        command.pre_exec(move || {
            let inet: libc::gid_t = 3003;
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                || libc::prctl(libc::PR_SET_KEEPCAPS, 0, 0, 0, 0) != 0
                || libc::setgroups(1, &inet) != 0
                || libc::setresgid(9999, 9999, 9999) != 0
                || libc::setresuid(9999, 9999, 9999) != 0
                || channel.is_some_and(|fd| libc::fcntl(fd, libc::F_SETFD, 0) < 0)
            {
                return Err(io::Error::last_os_error());
            }
            libc::umask(0o077);
            if interactive {
                // Create private directories only AFTER dropping uid/gid. Never
                // follow a .local symlink or let an unavailable cache stop Bash.
                libc::mkdir(c".cache".as_ptr(), 0o700);
                libc::mkdir(c".config".as_ptr(), 0o700);
                libc::mkdir(c".local".as_ptr(), 0o700);
                let local = libc::open(
                    c".local".as_ptr(),
                    libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                );
                if local >= 0 {
                    for child in [c"bin", c"share", c"state"] {
                        libc::mkdirat(local, child.as_ptr(), 0o700);
                    }
                    libc::close(local);
                }
            }
            Ok(())
        });
    }
    Ok(launch)
}

impl Launch {
    pub(crate) fn sudo_allowed(&self) -> bool {
        self.sudo_allowed
    }

    pub(crate) fn start(self, pid: u32) -> Broker {
        drop(self.child);
        Broker(tokio::spawn(async move {
            let mut data = vec![0u8; ipc::MAX_REQUEST];
            let mut jobs = JoinSet::new();
            loop {
                tokio::select! {
                    _ = jobs.join_next(), if !jobs.is_empty() => {},
                    received = ipc::next(&self.server, &mut data) => {
                        let Ok((n, [stdin, stdout, stderr, reply])) = received else { break };
                        if jobs.len() >= 8 {
                            ipc::reply(reply, 1, "too many sudo commands");
                            continue;
                        }
                        let state = self.state.clone();
                        let payload = data[..n].to_vec();
                        jobs.spawn(async move {
                            match execute(&state, pid, &payload, [stdin, stdout, stderr]).await {
                                Ok(code) => ipc::reply(reply, code, ""),
                                Err(error) => ipc::reply(reply, 1, &error.to_string()),
                            }
                        });
                    }
                }
            }
        }))
    }
}

fn resolve(name: &str) -> Result<String> {
    if clean_path(name) {
        return Ok(name.to_owned());
    }
    if name.is_empty() || name.contains('/') || name.starts_with('-') || matches!(name, "." | "..")
    {
        return Err("use a command name or absolute path".into());
    }
    for dir in ROOT_PATH.split(':') {
        let path = format!("{dir}/{name}");
        if Path::new(&path).is_file() {
            return Ok(path);
        }
    }
    Err(format!("{name}: command not found in sudo PATH").into())
}

// Keep root scratch out of the shared shell home. A directory lock lives
// as long as the request. The next request can reclaim a crashed peer's
// directory without racing another publisher or an in-flight command.
pub(super) struct Scratch {
    pub(super) path: PathBuf,
    _lease: File,
}

impl Scratch {
    pub(super) fn new(state: &Path) -> Result<Self> {
        let run = super::private_run_dir(state)?;
        let guard = File::open(&run)?;
        guard.lock()?;
        for entry in fs::read_dir(&run)?.flatten() {
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|s| s.strip_prefix("sudo-")) else {
                continue;
            };
            if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let path = entry.path();
            if let Ok(dir) = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(&path)
                && dir.metadata().is_ok_and(|m| super::private(&m))
                && dir.try_lock().is_ok()
            {
                let _ = fs::remove_dir_all(path);
            }
        }
        let path = run.join(format!("sudo-{}", super::nonce()?));
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        let scratch = Self {
            _lease: File::open(&path)?,
            path,
        };
        scratch._lease.try_lock()?;
        Ok(scratch)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

async fn execute(
    state: &Path,
    pid: u32,
    payload: &[u8],
    [input, output, error]: [File; 3],
) -> Result<u8> {
    let (noninteractive, mut argv): (bool, Vec<String>) = serde_json::from_slice(payload)?;
    if argv.is_empty() || argv.len() > 256 || argv.iter().any(|s| s.contains('\0')) {
        return Err("invalid sudo arguments".into());
    }
    argv[0] = resolve(&argv[0])?;
    let policy = Policy::load(state)?;
    if let Some(mode) = policy.decision(&argv)? {
        if noninteractive {
            return Err("device approval required".into());
        }
        approve(state, mode, &argv).await?;
        if Policy::load(state)? != policy {
            return Err("policy changed during approval".into());
        }
    }
    // Root gets no caller PATH, working directory, startup files or shell
    // expansion. Keep stdio and the original command's process group.
    let scratch = Scratch::new(state)?;
    let status = Command::new(&argv[0])
        .args(&argv[1..])
        .env_clear()
        .env("PATH", ROOT_PATH)
        .env("HOME", "/")
        .env("TMPDIR", &scratch.path)
        .env("TMP", &scratch.path)
        .env("TEMP", &scratch.path)
        .env("SHELL", SHELL)
        .env("USER", "root")
        .env("LOGNAME", "root")
        .env("ANDROID_ROOT", "/system")
        .env("ANDROID_DATA", "/data")
        .current_dir("/")
        .process_group(pid as i32)
        .stdin(input)
        .stdout(output)
        .stderr(error)
        .kill_on_drop(true)
        .status()
        .await?;
    Ok(status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)) as u8)
}

fn request(program: &str, noninteractive: bool, argv: Vec<String>) -> Result<ExitCode> {
    let payload = serde_json::to_vec(&(noninteractive, argv))?;
    if payload.len() > ipc::MAX_REQUEST {
        return Err(format!("{program} request exceeds 32 KiB").into());
    }
    let fd: RawFd = env::var(CHANNEL)
        .map_err(|_| format!("{program} is only available in an SSMCP shell"))?
        .parse()?;
    let (client, reply) = UnixDatagram::pair()?;
    client.set_read_timeout(Some(Duration::from_secs(60)))?;
    ipc::send(fd, &payload, [0, 1, 2, reply.as_raw_fd()])?;
    drop(reply);
    let mut data = [0; 2048];
    let n = client.recv(&mut data)?;
    if n == 0 {
        return Err(format!("empty {program} reply").into());
    }
    if n > 1 {
        eprintln!("{program}: {}", String::from_utf8_lossy(&data[1..n]));
    }
    Ok(ExitCode::from(data[0]))
}

pub(crate) fn sudo(mut argv: Vec<String>) -> Result<ExitCode> {
    let noninteractive = argv.first().is_some_and(|arg| arg == "-n");
    if noninteractive {
        argv.remove(0);
    }
    if argv.first().is_some_and(|arg| arg == "--") {
        argv.remove(0);
    }
    if argv.is_empty() {
        return Err("usage: sudo [-n] [--] COMMAND [ARG...]".into());
    }
    request("sudo", noninteractive, argv)
}

pub(super) fn parse_su_args(argv: Vec<String>) -> Result<(bool, Vec<String>)> {
    const USAGE: &str = "usage: su [-n] [-s SHELL] [-c COMMAND] [root|0] [-- COMMAND [ARG...]]";
    let mut noninteractive = false;
    let mut shell = String::from("sh");
    let mut command: Option<String> = None;
    let mut target_consumed = false;
    let mut iter = argv.into_iter().peekable();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-"
            | "-l"
            | "--login"
            | "-m"
            | "-p"
            | "--preserve-environment"
            | "-M"
            | "-mm"
            | "--mount-master" => {}
            "-n" => noninteractive = true,
            "-s" | "--shell" => {
                let value = iter.next().ok_or(USAGE)?;
                if value.is_empty() {
                    return Err(USAGE.into());
                }
                shell = value;
            }
            "-c" | "--command" => {
                let first = iter.next().ok_or(USAGE)?;
                let mut rest: Vec<String> = iter.collect();
                let joined = if rest.is_empty() {
                    first
                } else {
                    rest.insert(0, first);
                    rest.join(" ")
                };
                command = Some(joined);
                break;
            }
            "--" => {
                let rest: Vec<String> = iter.collect();
                if rest.is_empty() {
                    return Ok((noninteractive, vec![shell]));
                }
                return Ok((noninteractive, rest));
            }
            _ if arg.starts_with("--shell=") => {
                let value = &arg["--shell=".len()..];
                if value.is_empty() {
                    return Err(USAGE.into());
                }
                shell = value.to_owned();
            }
            _ if arg.starts_with("--command=") => {
                let first = arg["--command=".len()..].to_owned();
                let mut rest: Vec<String> = iter.collect();
                let joined = if rest.is_empty() {
                    first
                } else {
                    rest.insert(0, first);
                    rest.join(" ")
                };
                command = Some(joined);
                break;
            }
            _ if arg.starts_with('-') => {
                return Err(format!("unsupported su option: {arg}").into());
            }
            "root" | "0" if !target_consumed => {
                target_consumed = true;
            }
            _ if !target_consumed => {
                return Err("su only supports switching to root (uid 0)".into());
            }
            _ => {
                let mut rest = vec![arg];
                rest.extend(iter);
                return Ok((noninteractive, rest));
            }
        }
    }

    let resolved = match command {
        Some(cmd) => vec![shell, "-c".into(), cmd],
        None => vec![shell],
    };
    Ok((noninteractive, resolved))
}

pub(crate) fn su(argv: Vec<String>) -> Result<ExitCode> {
    let (noninteractive, resolved) = parse_su_args(argv)?;
    request("su", noninteractive, resolved)
}
