//! Foreground relay or local client. Connection details are emitted once as JSON.
pub(crate) mod access;
pub(crate) mod account;
pub(crate) mod agent;
#[cfg(target_os = "android")]
mod android_app;
pub(crate) mod attachments;
mod audit_view;
pub(crate) mod chat_io;
mod clipboard;
pub(crate) mod completion;
mod composer;
mod computer_control;
mod config;
mod connection_context;
pub(crate) mod context_memory;
mod control_only;
mod controller_accounts;
mod controller_command;
mod environment;
mod frontend;
#[cfg(target_os = "android")]
mod magisk;
#[cfg(target_os = "linux")]
mod session_activity;

#[cfg(test)]
mod account_compat_tests;
mod git_status;
mod handoff;
mod highlight;
#[cfg(test)]
mod incoming_tests;
pub(crate) mod input;
pub(crate) mod interface;
mod invite;
mod link_metrics;
#[cfg(target_os = "linux")]
mod local;
pub(crate) mod messaging;
pub(crate) mod notification;
#[cfg(all(test, unix))]
mod output_expiry_fixture;
mod panel;
mod paths;
pub(crate) mod presentation;
#[cfg(test)]
mod protocol_tests;
mod recovery;
pub(crate) mod references;
mod relay;
pub(crate) mod reload;
pub(crate) mod render;
pub mod replies;
pub(crate) mod steering;
pub(crate) mod terminal;
mod trust;
pub(crate) mod ui;
mod ui_command;
mod update;
pub(crate) use update::frontend_update;
mod version;
pub(crate) mod web_chat;
mod worker_control;
mod worker_window;
#[cfg(target_os = "linux")]
mod zero;

use crate::{
    backend::Backend,
    platform::{interrupt_signal, terminate_signal},
    runtime::Runtime,
    wire::{
        ClientMetadata, Frame, MAX_FRAME, MAX_INFLIGHT, Mode, VERSION, read_frame, validate_title,
        write_frame,
    },
};
use serde_json::json;
use std::{ffi::OsString, io, path::PathBuf, process::ExitStatus, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, BufReader},
    process::{Child, ChildStdout, Command},
    sync::{Mutex, mpsc, watch},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

const WORKER_WINDOW_CHILD_FLAG: &str = "--ssmcp-worker-window-child";

const HELP: &str = concat!(
    r#"ssmcp — make this device available to your MCP controller

"#,
    frontend::usage!(),
    r#"

Start
  ssmcp alice@relay.example           Open the TUI (default)
  ssmcp alice@relay.example --webui   Open the browser conversation
  ssmcp alice@relay.example --gui     Open the desktop app for this target
  ssmcp gui                           Open the desktop connection form
  ssmcp webui                         Open the browser connection form
  ssharness local                Start a same-machine MCP session on Linux
  ssharness mcp                  Start local MCP for your harness on Linux
  ssharness mcp install          Register that control endpoint in Codex
  ssmcp alice@relay.example     Make this device available to that account
  ssmcp USERNAME@SERVER --control-only Open a shell and show agent commands
  ssmcp list [--json]           List this OS user's saved local sessions
  ssmcp attach NAME             Reopen a running local session
  ssmcp attach NAME --read-only Observe a running local session

Manage
  login · join                  Authorize this device on its relay
  whoami · config               Read public account info and manage client settings
  controllers                   Review and approve controller accounts on this device
  context                     Saved local and HTTPS connection targets
  update [--check]              Update the installed client
  cleanup                      Inspect and clean registered workspace files
  paths [NAME ...]             Show configuration and state paths without startup
  tools [status|check|update]    Inspect or update this client's tool repository
  sessions · attach · service  Saved and background sessions
  overview                     Local sessions, agents, workers and commands
  computer                     Zuse CLI version and installation
  safety [status]              Show native filesystem safety coverage
  ui · 007                     Appearance and recovery

Options
  --name NAME   --title TEXT   --context NAME   --server URL   --context-root PATH
  --worker N    Open chat and a separate worker monitor in the foreground
  --daemon      Start a background service without opening terminal windows
  --version [--all]    Show the version or the locked dependency tree
  --no-watchdog  --theme NAME   --no-color

Background sessions
  ssmcp alice@relay.example --daemon --name workstation
  ssmcp sessions status workstation
  ssmcp sessions logs workstation
  ssmcp sessions stop workstation
  See ssmcp sessions --help for session management and --help-full for background options.

Same machine (Linux)
  1. Run ssharness local in the directory you want to control.
  2. Open /logs in that session. Add its MCP URL to your local MCP client
     (Codex: codex mcp add ssmcp-local --url URL), then authorize with the
     one-time code from /logs if prompted.
  3. Call list to select the live session, then discover tools with code_mode.
     Keep the MCP entry to reconnect to the running session.
  Tip: use ssharness local --listen 127.0.0.1:8765 for a stable URL across restarts.
  For a relay session, connect your MCP client to the URL in /logs and sign in
  on the controller as the account named by username@server.

Use ssmcp COMMAND --help for command options; --help-full lists advanced connection and executor flags.
Foreground --worker keeps chat here and opens a separate worker window.
Workers use remote agents by default; no local model starts.
In a connected chat: /help, @file, $skill, !command. From the initial conversation, Left at draft start opens Statistics; /sessions chooses recipients.
"#
);

const HELP_FULL: &str = concat!(
    r#"ssmcp — connect this device and manage its local sessions

"#,
    frontend::usage!(),
    r#"
       ssmcp username@server [options] --daemon [--name NAME]
       ssmcp username@server [options] --worker N [--daemon]
       ssharness mcp [local options]                       (Linux)
       ssharness mcp install [--harness codex] [--listen IP:PORT]  (Linux)
       ssmcp login USERNAME@SERVER [--no-browser]
       ssmcp join USERNAME@SERVER --token-stdin [--no-browser]
       ssmcp whoami [USERNAME@SERVER] [--json]
       ssmcp list [--json]
       ssmcp controllers [list|history] [--json]
       ssmcp controllers approve|revoke USERNAME@SERVER
       ssmcp controllers approve|revoke RELAY PROVIDER SUBJECT
       ssmcp config <set|get|unset> server [URL]
       ssmcp config path
       ssmcp paths [NAME ...] [--json | --plain] [--list]
       ssmcp context <create|list|show|inspect|use|rm> [options]
       ssmcp update [--check]
       ssmcp worktree create [REV] | release ID | cleanup [--dry-run] (Unix)
       ssmcp cleanup [--dry-run|--list|--config|--set-config FILE]
       ssmcp tools [status|check|update]
       ssmcp --version [--all]
       ssmcp trust <add|list|remove|path> [--server URL] [--public-key FILE|--pin PIN]
       ssmcp overview [--json] [--watch]
       ssmcp overview <show|state|jobs|exec|cancel|command> TARGET [arguments]
       ssmcp sessions list [--json]
       ssmcp sessions <status|start|stop|close|restart|auth|remove> NAME [--json]
       ssmcp sessions logs NAME [--lines N] [--pretty|--json]
       ssmcp sessions create NAME [--cwd DIR] [--json] [connection options] USERNAME@SERVER
       ssmcp attach [list] [--json]
       ssmcp attach [--local] [--read-only] [--] NAME
       ssmcp computer [version|download [VERSION]|install DOWNLOAD_ID|uninstall INSTALLATION_ID]
                      [--json]
       ssmcp service <install|uninstall|start|stop|restart|status|run> [options]
       ssmcp ui <show|check|init|preview> [--ui-config FILE]
       ssmcp 007 <install|upgrade|run|start|stop|status|uninstall|sessions> [options]

  --server URL         Relay for this command; overrides config and last connection
  --context NAME       Named local or HTTPS target; overrides SSMCP_CONTEXT and context use
  --input MODE         terminal (default), none, pipe, web, mcp-stdio, mcp-http or sock
  --input-host HOST    Loopback host for web or MCP HTTP (required)
  --input-port PORT    Port for web or MCP HTTP (required)
  --input-token-file PATH  Private bearer token file for web or MCP HTTP
  --input-socket PATH  Private Linux Unix socket path (default /tmp/ssmcp-UID/chat-input.sock)
  --agent RECIPIENT    Advanced chat recipient or explicitly configured local executor
  --worker N          Open chat plus a separate remote task monitor in the foreground
  --worker-k K        Resource share multiplier for explicit local worker executors (default 1)
  --load-harness NAME  Explicitly preload one native protocol outside worker mode
  --list-harnesses    List supported harness providers
  --agent-exec PATH    Absolute executable for exec; optional --agent-argv-file PATH
  --agent-peer ID      Exact native message recipient for ssmcp; also set --agent-account PROVIDER:SUBJECT
  --username NAME      Named account on the selected server
  --name NAME          Display name (default: hostname-pid)
  --daemon            Start a user-owned background service without terminal windows
                      With --worker N, run the worker pool in the background
  --cpu-limit PERCENT  Linux only, with --daemon or sessions create; 100% is one CPU
  --memory-limit SIZE  Linux only, with --daemon or sessions create; e.g. 512MiB
  --session-control    Grant this connection local saved-session management tools
  --control-only       Open a native shell and show command activity without chat
  --no-watchdog        Disable automatic reconnects (enabled by default)
  --watchdog           Enable automatic reconnects explicitly (compatibility flag)
  --reconnect-delay N  Initial retry delay, 1..=3600 seconds (default 5; bounded exponential backoff)
  --title TITLE        Session title in the header and agent list (max 512 UTF-8 bytes)
  --tty TERMINAL       Observe commands in reusable terminal windows (kitty, ztty, ...)
  --shell NAME|PATH    Preferred shell (Unix default: zrun, then the native shell)
  --context-root PATH  Add a read-only skill/instruction root (repeat up to 8 times)
  --log-format FORMAT  pretty (default), pretty-verbose, or jsonl
  --no-color           Disable ANSI colors (also honors NO_COLOR)
  --verbose            Alias for --log-format pretty-verbose
  --raw, --raw-events   Alias for --log-format jsonl
  --ui-config FILE     Local [ui] TOML; default ~/.config/ssmcp/config.toml
  --theme NAME         dark, codex-dark, nord, solarized, light, or minimal
  --timestamps         Show UTC timestamps on event headings
  --max-inline-output N  Maximum lines per buffered output block (default 8)
  --list-tools         List native and workspace tools as JSON, then exit
  --load-harness NAME  Preload one native protocol at startup
  --list-harnesses     List supported providers without starting them (optional --json)
  -- ARGS              Native arguments for an explicit --load-harness; never parsed as ssmcp flags

Native tools run in SSMCP. Connect other clients through MCP, or use explicit local commands.
--load-harness ssmcp requires -- --endpoint URL --token-env NAME [--socket PATH].
--load-harness zrun requires -- --socket /absolute/private/path (Linux).
The peer URL identifies an authenticated MCP gateway, not a device/session.
Tools keep their native schemas and permission/approval behavior.

Examples:
  ssmcp alice@ssmcp.lmm.best
  ssmcp alice@my-server.example:8443 --name laptop
  ssmcp config set server https://relay.example.com
  ssmcp whoami
  ssmcp alice@relay.example.com --name laptop
  ssmcp list
  ssmcp alice@relay.example.com --no-watchdog --name one-shot
  ssmcp service install --system --user alice
  sudo systemctl enable --now ssmcp
  ssmcp attach --local workstation
  ssmcp attach --read-only workstation

Background sessions:
  ssmcp alice@my-server.example --daemon --name workstation
  ssmcp alice@my-server.example --daemon --name workers --worker 2
  ssmcp sessions create runner --cwd /path/to/project alice@my-server.example

--daemon creates and starts a saved relay session in the current directory.
Choose a unique --name to manage it later. A background worker pool uses remote
executors by default and opens no chat or monitor window. Same-machine
`ssmcp local` requires a foreground terminal.
Use `ssmcp sessions --help` to inspect connection status, read live logs and manage
the saved session. Launching a session and connecting to the relay are separate
steps. Each saved session pins an executable copy. To adopt a newer executable,
recreate the session with the updated client.
The watchdog reconnects by default. Use --no-watchdog to disable reconnects or
--reconnect-delay N to tune the initial delay. These flags cannot be combined.
--daemon is incompatible with --list-tools.

Start a controlled device with ssmcp username@server. The account must already
exist on the relay. First-time device sign-in opens that relay's authorization
page. Check the short code and confirm the device. Its dedicated credential is
reused on later launches. Control apps authorize separately through MCP OAuth.
For an unattended device, run ssmcp login USERNAME@SERVER --no-browser first.
Create or manage the account on the relay portal. To inspect its public
information, use ssmcp whoami USERNAME@SERVER.

ssmcp list, sessions list and bare attach show this OS user's saved sessions.
Use ssmcp attach NAME to connect through local IPC. Use --read-only to observe
without taking input ownership, or -- before a literal name such as list.
Ctrl-] detaches while the session keeps running. For sessions on another
device, use the authorized MCP controller's list and connection-specific tools.
ssmcp gui open opens the browser workbench for existing sessions.
ssmcp gui serve hosts the same workbench without opening a browser.
It prints its loopback URL and private pairing-file path; see gui --help.
Redirected stdout (or jsonl mode) emits one connection JSON object. Add its URL to
an MCP client and authorize as the selected account.
Live input, output and native tool events appear on stderr as readable blocks.
Independent commands run concurrently and support status, output, wait and cancel.
Color is automatic on terminals; NO_COLOR or redirected stderr disables ANSI.
Unified diffs show old/new line numbers. --raw and --raw-events select jsonl.
--verbose expands folded output and shows the full original JSON event.
Workspace file operations are rooted at the startup directory. Loopback TCP
forwards work on every client; system rsync transfers require Linux clients.
Skill summaries and AGENTS.md views stay inside the workspace unless an operator
adds --context-root. These extra roots expose context documents, not file writes.
Keep this process running; Ctrl-C disconnects and stops local harnesses and jobs.
Install the persistent session manager with `ssmcp service install`; choose
--system with an explicit non-root owner for boot startup, or a per-user service.
New sessions use the running manager. Legacy --daemon also supports per-session
systemd --user, launchd and Task Scheduler when the manager is not installed.
--session-control explicitly grants this OS user's saved-session management.
New remote-created sessions inherit connection settings and stay in the current
workspace; children do not inherit this management grant.
Use sessions auth NAME to read private OAuth connection details explicitly.
Use the standalone Zuse CLI directly for desktop and browser operations.
SSMCP does not embed computer or browser control. The local `ssmcp computer`
command only queries, downloads, installs or uninstalls the Zuse CLI.
Managed installs do not replace an external executable or change PATH.
Background logs use JSONL without terminal colors; foreground display options
do not change service logging. Stopping a session suppresses its watchdog.
Reconnection starts a fresh client; jobs from the disconnected client are cleaned up.
"#
);

// A single reader owns every partial frame after Ready, including while a native
// backend starts. A separate persistent status channel records a closed bridge
// even when its frame queue has not yet been consumed.
// A reconnect owns its stderr reader, including early failures.
#[derive(Clone, Copy)]
enum TransportKind {
    Relay,
    #[cfg(any(target_os = "linux", test))]
    Local,
}

impl TransportKind {
    fn label(self) -> &'static str {
        match self {
            Self::Relay => "Relay transport",
            #[cfg(any(target_os = "linux", test))]
            Self::Local => "Local transport",
        }
    }

    fn event_source(self) -> &'static str {
        match self {
            Self::Relay => "relay",
            #[cfg(any(target_os = "linux", test))]
            Self::Local => "local",
        }
    }

    fn ended(self, status: io::Result<ExitStatus>) -> String {
        let label = self.label();
        match status {
            Ok(status) => format!("{label} exited before local backend readiness ({status})"),
            Err(error) => {
                format!("Could not wait for {label} during local backend startup: {error}")
            }
        }
    }

    fn registration_timeout(self) -> io::Error {
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!("{} registration timed out", self.label()),
        )
    }

    fn result_write_timeout(self) -> io::Error {
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "{} result write timed out; the operation may have executed. Inspect native state before retrying a mutating call.",
                self.label()
            ),
        )
    }
}

struct TransportStderr(JoinHandle<()>);

impl Drop for TransportStderr {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Incoming {
    transport_kind: TransportKind,
    frames: mpsc::Receiver<io::Result<Option<Frame>>>,
    closed: watch::Receiver<Option<String>>,
    task: JoinHandle<()>,
}

impl Incoming {
    fn start<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
        mut reader: BufReader<R>,
        transport_kind: TransportKind,
    ) -> Self {
        let (frames_tx, frames) = mpsc::channel(MAX_INFLIGHT);
        let (closed_tx, closed) = watch::channel(None);
        let task = tokio::spawn(async move {
            loop {
                let frame = read_frame(&mut reader).await;
                let error = match &frame {
                    Ok(None) => Some(format!(
                        "{} closed before tools became ready",
                        transport_kind.label()
                    )),
                    Err(error) => Some(format!(
                        "{} stream failed before tools became ready: {error}",
                        transport_kind.label()
                    )),
                    Ok(Some(Frame::Reject { message })) => {
                        if message == relay::AUTH_EXPIRED {
                            Some(message.clone())
                        } else {
                            Some(format!(
                                "{} server rejected the connection: {message}",
                                transport_kind.label()
                            ))
                        }
                    }
                    _ => None,
                };
                let finished = error.is_some();
                if let Some(error) = error {
                    let _ = closed_tx.send(Some(error));
                }
                if frames_tx.send(frame).await.is_err() || finished {
                    break;
                }
            }
        });
        Self {
            transport_kind,
            frames,
            closed,
            task,
        }
    }

    async fn disconnected(&mut self) -> String {
        loop {
            if let Some(error) = self.closed.borrow().clone() {
                return error;
            }
            if self.closed.changed().await.is_err() {
                return "Connection reader stopped before tools became ready".into();
            }
        }
    }

    // A relay can flush its final Reject and exit before this task consumes
    // stdout. Preserve that authorization outcome instead of treating the child
    // exit as a transient network failure and restarting the watchdog.
    async fn after_relay_exit(&mut self, fallback: String) -> String {
        timeout(Duration::from_secs(2), self.disconnected())
            .await
            .unwrap_or(fallback)
    }

    // A connected writer can fail before the relay's final Reject is read.
    // No queued work may run after that failure, but dropping this reader would
    // turn a revoked credential into a transient error and retry it. Drain the
    // bounded frame queue so even a reader blocked on a full queue can deliver
    // the raw rejection. One deadline bounds the whole drain, including peers
    // that keep sending ordinary frames. EOF, reader errors and timeout retain
    // the original error and its type.
    async fn after_connection_error(&mut self, fallback: crate::Error) -> crate::Error {
        if fallback.downcast_ref::<relay::PermanentFailure>().is_some() {
            return fallback;
        }
        let rejection = timeout(Duration::from_secs(2), async {
            loop {
                match self.frames.recv().await {
                    Some(Ok(Some(Frame::Reject { message }))) => return Some(message),
                    Some(Ok(Some(_))) => {}
                    Some(Ok(None)) | Some(Err(_)) | None => return None,
                }
            }
        })
        .await;
        if let Ok(Some(message)) = rejection {
            let error = relay::failure(message);
            if error.downcast_ref::<relay::PermanentFailure>().is_some() {
                return error;
            }
        }
        fallback
    }

    fn ensure_open(&self, process: &mut Child) -> Result<(), String> {
        if let Some(error) = self.closed.borrow().clone() {
            return Err(error);
        }
        if self.closed.has_changed().is_err() {
            return Err("Connection reader stopped before tools became ready".into());
        }
        // The process can exit before its reader task observes EOF (or a proxy
        // child can retain stdout). Check both sources before publishing a code.
        if let Some(status) = process.try_wait().map_err(|error| error.to_string())? {
            return Err(self.transport_kind.ended(Ok(status)));
        }
        Ok(())
    }

    async fn stop(&mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Options {
    #[cfg(target_os = "linux")]
    local: Option<local::Settings>,
    #[cfg(target_os = "linux")]
    activity: Option<session_activity::Activity>,
    destination: Option<String>,
    server: Option<String>,
    username: Option<String>,
    foreground_identity: Option<account::foreground_identity::Identity>,
    frontend_owned: bool,
    workbench: Option<Arc<crate::session::workbench::Workbench>>,
    temporary: bool,
    name: Option<String>,
    title: Option<String>,
    allow: Vec<String>,
    context_roots: Vec<PathBuf>,
    chat: chat_io::Settings,
    worker: Option<crate::worker::Config>,
    worker_window_child: bool,
    worker_window: Option<Mutex<WorkerController>>,
    list_tools: bool,
    daemon: bool,
    control_only: bool,
    resource_limits: crate::session::limits::Limits,
    session_control: bool,
    watchdog: bool,
    reconnect_delay_secs: u64,
    log_format: Option<render::LogFormat>,
    ui_config: Option<PathBuf>,
    theme: Option<ui::Theme>,
    timestamps: bool,
    max_inline_output: Option<usize>,
    no_color: bool,
    identity: Option<OsString>,
    port: Option<u16>,
    config: Option<OsString>,
    shell: Option<PathBuf>,
    tty: Option<String>,
    harness: Option<agent::Selection>,
}

impl Options {
    fn termination_signal(&self) -> io::Result<crate::platform::Signal> {
        let signal = terminate_signal()?;
        #[cfg(target_os = "linux")]
        if self.activity.is_some() {
            return signal.with_hangup();
        }
        Ok(signal)
    }

    fn terminal_frontend(&self) -> bool {
        !self.frontend_owned && self.chat.input == chat_io::Input::Terminal
    }

    fn chat_enabled(&self) -> bool {
        self.worker.is_none() && self.chat.input != chat_io::Input::None
    }

    fn forget_foreground(&self) -> crate::Result<()> {
        if let Some(identity) = &self.foreground_identity {
            identity.replace_previous(None)?;
        }
        Ok(())
    }

    #[cfg(test)]
    fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Option<Self>, String> {
        Self::parse_with_default(args, None)
    }

    fn parse_new(args: impl IntoIterator<Item = OsString>) -> Result<Option<Self>, String> {
        Self::parse_with_policy(args, None, true, false, true)
    }

    #[cfg(test)]
    fn parse_with_default(
        args: impl IntoIterator<Item = OsString>,
        default_destination: Option<&str>,
    ) -> Result<Option<Self>, String> {
        Self::parse_with_policy(
            args,
            default_destination,
            true,
            default_destination.is_some(),
            false,
        )
    }

    // Older saved manifests omitted --no-watchdog. Their recorded policy remains
    // authoritative as the parsing default; explicit flags must still match it.
    fn parse_saved(spec: &crate::session::SessionSpec) -> Result<Option<Self>, String> {
        // Published legacy harness records used --agent without any chat input
        // option. An explicit non-default chat recipient could only be saved
        // with a separate, background-capable input. Never reinterpret the
        // legacy argv as permission to send chat or to launch a harness.
        let mut args = spec.args.iter();
        let mut explicit_input = false;
        let mut explicit_worker = false;
        let mut ambiguous_agent = false;
        while let Some(arg) = args.next() {
            if arg == "--" {
                break;
            }
            match arg.as_str() {
                "--input" => {
                    explicit_input = true;
                    args.next();
                }
                "--worker" => {
                    explicit_worker = true;
                    args.next();
                }
                value if value.starts_with("--worker=") => explicit_worker = true,
                "--agent" => {
                    ambiguous_agent |= args.next().is_some_and(|value| value != "next-caller");
                }
                value if value.starts_with("--agent=") => {
                    ambiguous_agent |= value != "--agent=next-caller";
                }
                value if connection_option_takes_value(value) => {
                    args.next();
                }
                _ => {}
            }
        }
        if !explicit_input && ambiguous_agent && !explicit_worker {
            return Err("saved --agent has no explicit chat input and may select a legacy harness; recreate the session with --load-harness for protocol startup or configure a supported saved chat input and recipient".into());
        }
        let mut parsed = Self::parse_with_policy(
            spec.args.iter().map(OsString::from),
            None,
            spec.watchdog,
            true,
            false,
        )?;
        if parsed
            .as_ref()
            .is_some_and(|options| options.worker_window_child)
        {
            return Err(
                "the internal worker window marker cannot be saved as a background session".into(),
            );
        }
        if let Some(options) = &mut parsed
            && options.worker.is_some()
        {
            // A saved worker has no foreground monitor or chat input.
            options.chat.input = chat_io::Input::None;
        }
        Ok(parsed)
    }

    fn parse_with_policy(
        args: impl IntoIterator<Item = OsString>,
        default_destination: Option<&str>,
        default_watchdog: bool,
        legacy_destination: bool,
        new_connection: bool,
    ) -> Result<Option<Self>, String> {
        let mut args = args.into_iter().peekable();
        if args.peek().is_some_and(|arg| arg == "resume") {
            return Err(
                "conversation resume is no longer available; start ssmcp for a live session".into(),
            );
        }
        let mcp_mode = args.peek().is_some_and(|arg| arg == "mcp");
        let mut local_mode = mcp_mode || args.peek().is_some_and(|arg| arg == "local");
        if local_mode {
            args.next();
        }
        #[cfg(not(target_os = "linux"))]
        if local_mode {
            return Err("ssmcp local currently requires Linux".into());
        }
        #[cfg(target_os = "linux")]
        let (mut listen, mut public_url, mut socket) = (
            mcp_mode.then(|| local::install::default_listener().to_string()),
            None,
            None,
        );
        let mut destination = None;
        let mut server = None;
        let mut context = None;
        let mut username = None;
        let mut ssh = false;
        let mut name = None;
        let mut title = None;
        let mut context_roots = Vec::new();
        let mut chat = chat_io::Flags::default();
        let mut worker_count = None;
        let mut worker_factor = None;
        let mut worker_window_child = false;
        let mut list_tools = false;
        let mut daemon = false;
        let mut control_only = false;
        let mut resource_limits = crate::session::limits::Limits::default();
        let mut session_control = false;
        let mut watchdog = default_watchdog;
        let mut explicit_watchdog = None;
        let mut reconnect_delay_secs = None;
        let mut log_format = None;
        let mut ui_config = None;
        let mut theme = None;
        let mut timestamps = false;
        let mut max_inline_output = None;
        let mut no_color = false;
        let (mut identity, mut port, mut config) = (None, None, None);
        let mut shell = None;
        let mut tty = None;
        let mut harness_name = None;
        let mut harness_arguments = Vec::new();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some(WORKER_WINDOW_CHILD_FLAG) => {
                    if std::mem::replace(&mut worker_window_child, true) {
                        return Err(
                            "the internal worker window marker may be supplied only once".into(),
                        );
                    }
                }
                Some("--worker" | "--worker-k") => {
                    let name = arg.to_str().expect("matched UTF-8 worker flag");
                    let value = args
                        .next()
                        .ok_or_else(|| format!("{name} requires a value"))?
                        .into_string()
                        .map_err(|_| format!("{name} must be UTF-8"))?;
                    let target = if name == "--worker" {
                        &mut worker_count
                    } else {
                        &mut worker_factor
                    };
                    if target.replace(value).is_some() {
                        return Err(format!("{name} may be supplied only once"));
                    }
                }
                Some(value)
                    if value.starts_with("--worker=") || value.starts_with("--worker-k=") =>
                {
                    let (name, value) = value.split_once('=').expect("worker equals flag");
                    let target = if name == "--worker" {
                        &mut worker_count
                    } else {
                        &mut worker_factor
                    };
                    if target.replace(value.to_owned()).is_some() {
                        return Err(format!("{name} may be supplied only once"));
                    }
                }
                Some("--load-harness") => {
                    if harness_name.is_some() {
                        return Err("--load-harness may be supplied only once".into());
                    }
                    harness_name = Some(
                        args.next()
                            .ok_or(
                                "--load-harness requires a provider; use ssmcp --list-harnesses",
                            )?
                            .into_string()
                            .map_err(|_| "--load-harness must be UTF-8")?,
                    );
                }
                Some(value) if value.starts_with("--load-harness=") => {
                    if harness_name
                        .replace(value["--load-harness=".len()..].to_owned())
                        .is_some()
                    {
                        return Err("--load-harness may be supplied only once".into());
                    }
                }
                Some("--") => {
                    if harness_name.is_none() {
                        return Err("arguments after -- require an explicit --load-harness".into());
                    }
                    harness_arguments.extend(args.by_ref());
                    break;
                }
                Some(value) if value.starts_with("--agent=") => {
                    chat.set("--agent", OsString::from(&value["--agent=".len()..]))?;
                }
                Some("-h" | "--help") => {
                    #[cfg(target_os = "linux")]
                    if local_mode {
                        print!("{}", if mcp_mode { local::install::HELP } else { local::HELP });
                        return Ok(None);
                    }
                    print!("{HELP}");
                    return Ok(None);
                }
                Some("--help-full") => {
                    print!("{HELP_FULL}");
                    return Ok(None);
                }
                Some("--all") => return Err("--all requires a top-level --version request".into()),
                Some("-V" | "--version") => {
                    return Err("use --version alone or with --all at the top level".into());
                }
                Some("-t" | "--type" | "--backend") => {
                    return Err("harness selection was removed; remove -t/--type/--backend and connect directly: ssmcp [options] user@server; optional harnesses load only when explicitly requested".into());
                }
                Some(value)
                    if value.starts_with("--type=")
                        || value.starts_with("--backend=")
                        || value.starts_with("-t=") =>
                {
                    return Err("harness selection was removed; remove -t/--type/--backend; optional harnesses load only when explicitly requested".into());
                }
                Some("--ssh") => ssh = true,
                #[cfg(target_os = "linux")]
                Some("--socket") => {
                    if socket.is_some() {
                        return Err("--socket may be supplied only once".into());
                    }
                    socket = Some(
                        args.next_if(|value| !value.to_string_lossy().starts_with('-'))
                            .map(std::path::PathBuf::from),
                    );
                }
                #[cfg(target_os = "linux")]
                Some(value) if value.starts_with("--socket=") => {
                    if socket.is_some() {
                        return Err("--socket may be supplied only once".into());
                    }
                    socket = Some(Some(std::path::PathBuf::from(&value["--socket=".len()..])));
                }
                #[cfg(target_os = "linux")]
                Some("--listen") => {
                    let value = args.next().ok_or("--listen requires IP:PORT")?;
                    listen = Some(value.into_string().map_err(|_| "--listen must be UTF-8")?);
                }
                #[cfg(target_os = "linux")]
                Some("--public-url") => {
                    let value = args
                        .next()
                        .ok_or("--public-url requires https://NAME.local")?;
                    public_url = Some(
                        value
                            .into_string()
                            .map_err(|_| "--public-url must be UTF-8")?,
                    );
                }
                Some("--no-browser") => {} // Accepted for previously saved startup commands.
                Some("--account-compat") => {
                    return Err(
                        "--account-compat was removed; connect with ssmcp username@server".into(),
                    );
                }
                Some("--register") => return Err("Register the owner account in the relay web portal, then connect this device with ssmcp username@server".into()),
                Some("--username") => {
                    let value = args.next().ok_or("--username requires a name")?;
                    username = Some(crate::username::normalize(
                        value.to_str().ok_or("--username must be UTF-8")?,
                    )?);
                }
                Some("--server") => {
                    if server.is_some() {
                        return Err("--server may be supplied only once".into());
                    }
                    let value = args
                        .next()
                        .ok_or("--server requires an HTTPS origin")?
                        .into_string()
                        .map_err(|_| "--server must be UTF-8")?;
                    server = Some(account::normalize_server(&value).map_err(|e| e.to_string())?);
                }
                Some("--context") => {
                    let value = args.next().ok_or("--context requires a name")?;
                    connection_context::set_name(
                        &mut context,
                        value.to_str().ok_or("--context must be UTF-8")?,
                    )
                    .map_err(|e| e.to_string())?;
                }
                Some(value) if value.starts_with("--context=") => {
                    connection_context::set_name(&mut context, &value["--context=".len()..])
                        .map_err(|e| e.to_string())?;
                }
                Some("--name") => {
                    name = Some(
                        args.next()
                            .ok_or("--name requires a client name")?
                            .into_string()
                            .map_err(|_| "client name must be UTF-8")?,
                    );
                }
                Some("--title") => {
                    title = Some(
                        args.next()
                            .ok_or("--title requires a session title")?
                            .into_string()
                            .map_err(|_| "session title must be UTF-8")?,
                    );
                }
                Some(value) if value.starts_with("--title=") => {
                    title = Some(value["--title=".len()..].to_owned());
                }
                Some(value) if value == "--allow" || value.starts_with("--allow=") => {
                    return Err("--allow was removed; connect as username@server, then use /allow add USER in the live session".into());
                }
                Some("--context-root") => {
                    if context_roots.len() >= 8 {
                        return Err("--context-root accepts at most 8 directories".into());
                    }
                    let value = args.next().ok_or("--context-root requires a directory")?;
                    if value.is_empty()
                        || value.to_string_lossy().len() > 4096
                        || value.to_string_lossy().chars().any(char::is_control)
                    {
                        return Err("--context-root requires a valid directory path".into());
                    }
                    let path = PathBuf::from(value)
                        .canonicalize()
                        .map_err(|error| format!("--context-root: {error}"))?;
                    if !path.is_dir() {
                        return Err("--context-root must name an existing directory".into());
                    }
                    context_roots.push(path);
                }
                Some("--list-tools") => list_tools = true,
                Some("--no-setup") => {}
                Some("--portal") => return Err("--portal has been replaced by --server URL".into()),
                Some("--daemon") => daemon = true,
                Some("--control-only") => control_only = true,
                Some(flag @ ("--cpu-limit" | "--memory-limit")) => {
                    let value = args
                        .next()
                        .and_then(|value| value.into_string().ok())
                        .ok_or_else(|| format!("{flag} requires a UTF-8 value"))?;
                    resource_limits.set(flag, &value)?;
                }
                Some(value)
                    if value.starts_with("--cpu-limit=")
                        || value.starts_with("--memory-limit=") =>
                {
                    let (flag, value) = value.split_once('=').expect("limit assignment");
                    resource_limits.set(flag, value)?;
                }
                Some("--session-control") => session_control = true,
                Some("--watchdog" | "--no-watchdog") => {
                    let enabled = arg == "--watchdog";
                    if explicit_watchdog.is_some_and(|previous| previous != enabled) {
                        return Err("--watchdog and --no-watchdog cannot be combined".into());
                    }
                    explicit_watchdog = Some(enabled);
                    watchdog = enabled;
                }
                Some("--reconnect-delay") => {
                    reconnect_delay_secs = Some(
                        args.next()
                            .and_then(|value| {
                                value.to_str().and_then(|value| value.parse::<u64>().ok())
                            })
                            .filter(|value| (1..=3600).contains(value))
                            .ok_or("--reconnect-delay must be in 1..=3600 seconds")?,
                    );
                }
                Some("--log-format") => {
                    let value = args
                        .next()
                        .ok_or("--log-format requires pretty, pretty-verbose, or jsonl")?;
                    log_format = Some(render::LogFormat::parse(
                        value.to_str().ok_or("--log-format must be UTF-8")?,
                    )?);
                }
                Some("--no-color") => no_color = true,
                Some("--verbose") => log_format = Some(render::LogFormat::PrettyVerbose),
                Some("--raw" | "--raw-events") => log_format = Some(render::LogFormat::Jsonl),
                Some("--ui-config") => {
                    ui_config = Some(PathBuf::from(
                        args.next().ok_or("--ui-config requires a file")?,
                    ))
                }
                Some("--theme") => {
                    let value = args.next().ok_or("--theme requires a name")?;
                    theme = Some(ui::Theme::parse(
                        value.to_str().ok_or("--theme must be UTF-8")?,
                    )?);
                }
                Some("--timestamps") => timestamps = true,
                Some("--max-inline-output") => {
                    max_inline_output = Some(
                        args.next()
                            .and_then(|a| a.to_str().and_then(|v| v.parse::<usize>().ok()))
                            .filter(|n| (1..=10000).contains(n))
                            .ok_or("--max-inline-output must be in 1..=10000")?,
                    );
                }
                Some("-i" | "--identity") => {
                    identity = Some(args.next().ok_or("--identity requires a file")?)
                }
                Some("-F") => config = Some(args.next().ok_or("-F requires a file")?),
                Some("-p") => {
                    port = Some(
                        args.next()
                            .and_then(|p| p.to_str().and_then(|s| s.parse::<u16>().ok()))
                            .filter(|p| *p > 0)
                            .ok_or("-p requires a port in 1..=65535")?,
                    );
                }
                Some("--tty") => {
                    let value = args
                        .next()
                        .ok_or("--tty requires a terminal executable")?
                        .into_string()
                        .map_err(|_| "--tty must be UTF-8")?;
                    crate::observer::validate_terminal(&value)?;
                    tty = Some(value);
                }
                Some(value) if value.starts_with("--tty=") => {
                    let value = &value["--tty=".len()..];
                    crate::observer::validate_terminal(value)?;
                    tty = Some(value.into());
                }
                Some(flag) if chat_io::takes_value(flag) => {
                    let value = args
                        .next()
                        .ok_or_else(|| format!("{flag} requires a value"))?;
                    if flag == "--agent" {
                        match value.to_str() {
                            Some("-h" | "--help") => {
                                print!("{HELP}");
                                return Ok(None);
                            }
                            Some("--help-full") => {
                                print!("{HELP_FULL}");
                                return Ok(None);
                            }
                            _ => {}
                        }
                    }
                    chat.set(flag, value)?;
                }
                Some("--shell") => {
                    let path = PathBuf::from(
                        args.next()
                            .ok_or("--shell requires a name or absolute path")?,
                    );
                    crate::platform::ShellPreference::validate(&path)?;
                    shell = Some(path);
                }
                Some(value) if !value.starts_with('-') && destination.is_none() => {
                    destination = Some(value.to_owned())
                }
                _ => return Err("unexpected argument; see ssmcp --help".into()),
            }
        }
        let worker = match worker_count {
            Some(count) => Some(crate::worker::Config::parse(
                &count,
                worker_factor.as_deref(),
            )?),
            None if worker_factor.is_some() => return Err("--worker-k requires --worker N".into()),
            None => None,
        };
        let mut chat = if worker.is_some() {
            chat.finish_for_worker(true)?
        } else {
            chat.finish()?
        };
        #[cfg(not(target_os = "linux"))]
        if worker.is_some() && chat.agent != chat_io::Agent::Remote {
            return Err("local worker executors require Linux cgroup v2 and the user's systemd manager; omit --agent to use the remote task pool".into());
        }
        if worker.is_some()
            && (list_tools
                || harness_name.is_some()
                || !matches!(chat.input, chat_io::Input::Terminal | chat_io::Input::None))
        {
            return Err("--worker opens chat and a separate worker window; omit --list-tools, --load-harness and external chat inputs".into());
        }
        if worker.is_some() && daemon {
            chat.input = chat_io::Input::None;
        }
        if worker_window_child
            && (worker.is_none() || daemon || chat.input != chat_io::Input::Terminal)
        {
            return Err(
                "the internal worker window marker requires a foreground --worker monitor".into(),
            );
        }
        if list_tools && !chat.arguments().is_empty() {
            return Err("--list-tools cannot configure chat input or an agent".into());
        }
        let harness = harness_name
            .as_deref()
            .map(|name| agent::Selection::new(name, harness_arguments))
            .transpose()?;
        if context.is_some() && !new_connection {
            return Err("saved sessions must record a concrete server, not --context".into());
        }
        if context.is_some() && list_tools {
            return Err("--list-tools does not select a connection context".into());
        }
        if new_connection && !list_tools {
            if let Some(name) = context.as_deref() {
                let explicit = local_mode
                    || destination.is_some()
                    || server.is_some()
                    || ssh
                    || identity.is_some()
                    || port.is_some()
                    || config.is_some();
                let selected = connection_context::resolve(Some(name), explicit)
                    .map_err(|error| error.to_string())?;
                local_mode =
                    selected.is_some_and(|s| s.endpoint == connection_context::Endpoint::Local);
            }
            if !local_mode && destination.is_none() {
                return Err(frontend::missing_target().into());
            }
        }
        #[cfg(not(target_os = "linux"))]
        if local_mode {
            return Err("ssmcp local currently requires Linux".into());
        }
        #[cfg(target_os = "linux")]
        let mut local = local_mode.then(local::Settings::default);
        #[cfg(target_os = "linux")]
        {
            if let Some(path) = socket {
                local
                    .as_mut()
                    .ok_or("--socket is only available with a local connection")?
                    .set_socket(path)?;
            }
            if let Some(value) = listen {
                local
                    .as_mut()
                    .ok_or("--listen is only available with a local connection")?
                    .set_listen(&value)?;
            }
            if let Some(value) = public_url {
                local
                    .as_mut()
                    .ok_or("--public-url is only available with a local connection")?
                    .set_public_url(&value)?;
            }
        }
        if local_mode
            && (destination.is_some()
                || server.is_some()
                || username.is_some()
                || ssh
                || identity.is_some()
                || port.is_some()
                || config.is_some()
                || daemon
                || session_control
                || list_tools)
        {
            return Err("ssmcp local is a foreground OS-user session; omit destinations, account/SSH options, --daemon, --session-control and --list-tools".into());
        }
        #[cfg(target_os = "linux")]
        if let Some(settings) = &local {
            settings.validate()?;
        }
        if !local_mode && destination.is_none() && server.is_none() && !list_tools {
            destination = default_destination.map(str::to_owned);
        }
        // Explicit SSH switches and old saved manifests retain their established
        // transport. A new username@host invocation always selects HTTPS.
        ssh |= identity.is_some() || port.is_some() || config.is_some();
        if !ssh
            && !legacy_destination
            && let Some(target) = destination.as_deref().filter(|value| value.contains('@'))
        {
            let (account_name, origin) =
                account::parse_target(target).map_err(|e| e.to_string())?;
            if username
                .as_ref()
                .is_some_and(|value| value != &account_name)
            {
                return Err("--username differs from the username in the destination".into());
            }
            if server.as_ref().is_some_and(|value| value != &origin) {
                return Err("--server differs from the server in the destination".into());
            }
            username = Some(account_name);
            server = Some(origin);
            destination = None;
        }
        if new_connection && !ssh && destination.is_some() {
            return Err("unrecognized command or destination; see ssmcp --help. For tool sources use ssmcp tools [status|check|update]; for a connection use ssmcp username@server".into());
        }
        if username.is_some() && (destination.is_some() || ssh) {
            return Err("a username selects HTTPS and cannot be combined with SSH options".into());
        }
        if ssh && destination.is_none() {
            return Err("--ssh and SSH options require an explicit SSH destination".into());
        }
        if let Some(destination) = &destination {
            validate_destination(destination)?;
        }
        if server.is_some()
            && (destination.is_some() || identity.is_some() || port.is_some() || config.is_some())
        {
            return Err(
                "--server uses HTTPS and cannot be combined with an SSH destination or SSH options"
                    .into(),
            );
        }
        if list_tools && (server.is_some() || username.is_some()) {
            return Err(
                "--list-tools is local and cannot be combined with an account destination".into(),
            );
        }
        if !resource_limits.is_empty() && (list_tools || local_mode) {
            return Err("resource limits require a background relay session".into());
        }
        if list_tools && destination.is_some() {
            return Err("--list-tools is local and does not take an SSH destination".into());
        }
        if list_tools
            && (daemon || explicit_watchdog == Some(true) || reconnect_delay_secs.is_some())
        {
            return Err(
                "--list-tools cannot be combined with --daemon, --watchdog or --reconnect-delay"
                    .into(),
            );
        }
        if list_tools {
            watchdog = false;
        }
        if reconnect_delay_secs.is_some() && !watchdog {
            return Err("--reconnect-delay cannot be combined with --no-watchdog".into());
        }
        if control_only {
            if worker.is_some()
                || session_control
                || harness.is_some()
                || tty.is_some()
                || list_tools
                || local_mode
                || !resource_limits.is_empty()
                || !context_roots.is_empty()
                || !chat.arguments().is_empty()
                || explicit_watchdog == Some(true)
                || reconnect_delay_secs.is_some()
            {
                return Err("--control-only requires a relay connection; omit worker, chat/agent, harness, TTY observer, context, session-control, resource limits and reconnect options".into());
            }
            chat.input = chat_io::Input::None;
            watchdog = false;
        }
        validate_title(title.as_deref())?;
        if let Some(name) = &name
            && (name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control))
        {
            return Err("client name must be nonempty, contain no control characters, and be at most 128 bytes".into());
        }
        Ok(Some(Self {
            #[cfg(target_os = "linux")]
            local,
            #[cfg(target_os = "linux")]
            activity: None,
            destination,
            server,
            username,
            foreground_identity: None,
            frontend_owned: false,
            workbench: None,
            temporary: false,
            name,
            title,
            allow: Vec::new(),
            context_roots,
            chat,
            worker,
            worker_window_child,
            worker_window: None,
            list_tools,
            daemon,
            control_only,
            resource_limits,
            session_control,
            watchdog,
            reconnect_delay_secs: reconnect_delay_secs.unwrap_or(5),
            log_format,
            ui_config,
            theme,
            timestamps,
            max_inline_output,
            no_color,
            identity,
            port,
            config,
            shell,
            tty,
            harness,
        }))
    }

    fn is_local(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.local.is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    fn shell_preference(&self) -> crate::Result<crate::platform::ShellPreference> {
        let choice = match &self.shell {
            Some(shell) => crate::platform::ShellPreference::new(Some(shell), true),
            None => crate::platform::ShellPreference::new(config::shell()?.as_deref(), false),
        };
        Ok(choice)
    }

    fn metadata(&self) -> crate::Result<ClientMetadata> {
        let hostname = crate::platform::hostname()?;
        let cwd = std::env::current_dir()?
            .into_os_string()
            .into_string()
            .map_err(|_| "client cwd must be UTF-8")?;
        let short_hostname: String = hostname.chars().take(24).collect();
        let metadata = ClientMetadata {
            title: self.title.clone(),
            name: self
                .name
                .clone()
                .unwrap_or_else(|| format!("{short_hostname}-{}", std::process::id())),
            cwd,
            hostname,
            allow: self.allow.clone(),
        };
        metadata.validate()?;
        Ok(metadata)
    }

    fn worker_window_arguments(&self, args: &[OsString]) -> Option<Vec<OsString>> {
        if self.worker_window_child
            || self.daemon
            || self.list_tools
            || self.chat.input != chat_io::Input::Terminal
        {
            return None;
        }
        let worker = self.worker?;
        worker_arguments(args, worker.count, true, false).ok()
    }

    fn become_worker_controller(&mut self) {
        self.worker = None;
        // Executor flags belong only to the child; the controller uses ordinary chat.
        self.chat = chat_io::Settings::default();
    }

    /// Store only validated connection settings. Service stdout/stderr have a
    /// fixed non-interactive format, so display themes are deliberately omitted.
    fn session_spec(&self) -> crate::Result<crate::session::SessionSpec> {
        if self.is_local() {
            return Err(
                "local sessions currently run in the foreground; keep this terminal open".into(),
            );
        }
        let metadata = self.metadata()?;
        let mut args = vec![OsString::from("--name"), OsString::from(&metadata.name)];
        if self.control_only {
            args.push(OsString::from("--control-only"));
        } else {
            args.extend_from_slice(self.chat.arguments());
        }
        if let Some(worker) = self.worker {
            args.extend([
                OsString::from("--worker"),
                OsString::from(worker.count.to_string()),
                OsString::from("--worker-k"),
                OsString::from(worker.factor.to_string()),
            ]);
        }
        for (flag, value) in [("-i", &self.identity), ("-F", &self.config)] {
            if let Some(value) = value {
                args.extend([
                    OsString::from(flag),
                    std::path::absolute(value)?.into_os_string(),
                ]);
            }
        }
        if let Some(port) = self.port {
            args.extend([OsString::from("-p"), OsString::from(port.to_string())]);
        }
        if let Some(title) = &self.title {
            args.extend([OsString::from("--title"), OsString::from(title)]);
        }
        for path in &self.context_roots {
            args.extend([
                OsString::from("--context-root"),
                path.clone().into_os_string(),
            ]);
        }
        if let Some(tty) = &self.tty {
            args.extend([OsString::from("--tty"), OsString::from(tty)]);
        }
        if let Some(shell) = &self.shell {
            args.extend([OsString::from("--shell"), shell.clone().into_os_string()]);
        }
        args.extend(
            self.resource_limits
                .arguments()
                .into_iter()
                .map(OsString::from),
        );
        if self.watchdog {
            args.extend([
                OsString::from("--watchdog"),
                OsString::from("--reconnect-delay"),
                OsString::from(self.reconnect_delay_secs.to_string()),
            ]);
        } else {
            args.push(OsString::from("--no-watchdog"));
        }
        if self.session_control {
            args.push(OsString::from("--session-control"));
        }
        if let Some(server) = &self.server {
            args.extend([OsString::from("--server"), OsString::from(server)]);
            if let Some(username) = &self.username {
                args.extend([OsString::from("--username"), OsString::from(username)]);
            }
        } else {
            // Explicitly serialize the legacy transport; @ no longer chooses SSH.
            args.push(OsString::from("--ssh"));
            args.push(OsString::from(
                self.destination
                    .as_ref()
                    .ok_or("missing connection destination")?,
            ));
        }
        if let Some(harness) = &self.harness {
            harness.append_saved(&mut args);
        }
        let args = args
            .into_iter()
            .map(|arg| {
                arg.into_string()
                    .map_err(|_| "background session arguments must be UTF-8".into())
            })
            .collect::<crate::Result<Vec<_>>>()?;
        Ok(crate::session::SessionSpec {
            name: metadata.name,
            cwd: PathBuf::from(metadata.cwd),
            args,
            watchdog: self.watchdog,
            reconnect_delay_secs: self.reconnect_delay_secs,
        })
    }

    #[cfg(test)]
    fn command(&self) -> Command {
        let mut command = Command::new("ssh");
        command.arg("-T");
        // OpenSSH uses the first value for each option, so enforce these before user config.
        for option in [
            "PreferredAuthentications=publickey",
            "PubkeyAuthentication=yes",
            "PasswordAuthentication=no",
            "KbdInteractiveAuthentication=no",
            "GSSAPIAuthentication=no",
            "HostbasedAuthentication=no",
            "ForwardAgent=no",
            "ForwardX11=no",
            "ClearAllForwardings=yes",
            "ControlMaster=no",
            "ControlPath=none",
            "RequestTTY=no",
            "ConnectTimeout=8",
            "ConnectionAttempts=1",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=3",
        ] {
            command.args(["-o", option]);
        }
        if let Some(path) = &self.identity {
            command.arg("-i").arg(path);
        }
        if let Some(port) = self.port {
            command.arg("-p").arg(port.to_string());
        }
        if let Some(config) = &self.config {
            command.arg("-F").arg(config);
        }
        command
            .arg("--")
            .arg(self.destination.as_ref().expect("SSH destination"))
            .args(["ssmcpd", "attach"]);
        command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        command
    }
}

/// Validate a persistent worker before the supervisor accepts its definition.
pub(crate) fn validate_session_spec(spec: &crate::session::SessionSpec) -> crate::Result<()> {
    let mut args = spec.args.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if matches!(
            arg.as_str(),
            "--help" | "--help-full" | "-h" | "--version" | "-V"
        ) {
            return Err("saved sessions cannot contain help or version actions".into());
        }
        if connection_option_takes_value(arg) {
            args.next();
        }
    }
    let options =
        Options::parse_saved(spec)?.ok_or("saved session must contain connection options")?;
    options.resource_limits.require_background(true)?;
    if options.worker.is_some() && options.chat.input != chat_io::Input::None {
        return Err("saved worker pools must disable chat input internally".into());
    }
    options.chat.validate_saved_input()?;
    if options.daemon
        || options.list_tools
        || (options.destination.is_none() && options.server.is_none())
        || options.name.as_deref() != Some(spec.name.as_str())
        || options.watchdog != spec.watchdog
        || options.reconnect_delay_secs != spec.reconnect_delay_secs
        || !spec.cwd.is_absolute()
        || !spec.cwd.is_dir()
    {
        return Err(
            "saved session arguments do not match its name, working directory or reconnect policy"
                .into(),
        );
    }
    Ok(())
}

/// Read limit settings without reopening context roots or resolving credentials.
/// Values of other options and arguments after "--" are never treated as flags.
pub(crate) fn saved_resource_limits(
    spec: &crate::session::SessionSpec,
) -> crate::Result<crate::session::limits::Limits> {
    let mut limits = crate::session::limits::Limits::default();
    let mut args = spec.args.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if matches!(arg.as_str(), "--cpu-limit" | "--memory-limit") {
            let value = args
                .next()
                .ok_or_else(|| format!("{arg} requires a value"))?;
            limits.set(arg, value)?;
        } else if let Some((flag @ ("--cpu-limit" | "--memory-limit"), value)) = arg.split_once('=')
        {
            limits.set(flag, value)?;
        } else if connection_option_takes_value(arg) {
            args.next();
        }
    }
    Ok(limits)
}

/// Read the chat mode of an already validated saved session without opening
/// context roots or resolving the session's credentials.
pub(crate) fn saved_chat_enabled(spec: &crate::session::SessionSpec) -> bool {
    let mut args = spec.args.iter();
    let mut enabled = true;
    let mut worker = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--" => break,
            "--input" => enabled = args.next().is_none_or(|value| value != "none"),
            "--worker" => {
                worker = true;
                args.next();
            }
            value if value.starts_with("--worker=") => worker = true,
            arg if connection_option_takes_value(arg) => {
                args.next();
            }
            _ => {}
        }
    }
    enabled && !worker
}

/// Read display metadata without reopening optional context roots or transports.
pub(crate) fn session_title(spec: &crate::session::SessionSpec) -> crate::Result<Option<String>> {
    let mut args = spec.args.iter();
    let mut title = None;
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if arg == "--title" {
            title = Some(args.next().ok_or("saved session title is missing")?.clone());
        } else if let Some(value) = arg.strip_prefix("--title=") {
            title = Some(value.to_owned());
        } else if connection_option_takes_value(arg) {
            args.next();
        }
    }
    validate_title(title.as_deref())?;
    Ok(title)
}

/// Child sessions inherit connection identity, but not host-management authority.
pub(crate) fn child_session_spec(
    template: &crate::session::SessionSpec,
    name: String,
    cwd: PathBuf,
    title: Option<String>,
    watchdog: Option<bool>,
    reconnect_delay_secs: Option<u64>,
) -> crate::Result<crate::session::SessionSpec> {
    let mut options =
        Options::parse_saved(template)?.ok_or("invalid management connection template")?;
    if !matches!(
        options.chat.input,
        chat_io::Input::Terminal | chat_io::Input::None
    ) || options.chat.agent != chat_io::Agent::NextCaller
    {
        return Err(
            "remote child sessions cannot inherit a privately authorized chat input or agent"
                .into(),
        );
    }
    options.name = Some(name);
    options.title = title.or(options.title);
    options.daemon = false;
    options.session_control = false;
    options.watchdog = watchdog.unwrap_or(template.watchdog);
    options.reconnect_delay_secs = reconnect_delay_secs.unwrap_or(template.reconnect_delay_secs);
    if reconnect_delay_secs.is_some() && !options.watchdog {
        return Err("reconnect_delay_secs requires watchdog=true".into());
    }
    if !options.watchdog {
        options.reconnect_delay_secs = 5;
    }
    if !(1..=3600).contains(&options.reconnect_delay_secs) {
        return Err("reconnect delay must be 1–3600 seconds".into());
    }
    let mut spec = options.session_spec()?;
    spec.cwd = cwd;
    crate::wire::validate_title(options.title.as_deref())?;
    validate_session_spec(&spec)?;
    Ok(spec)
}

fn session_control(
    options: &Options,
    current_session: Option<&crate::session::Runner>,
) -> crate::Result<Option<crate::session::control::Control>> {
    if !options.session_control {
        return Ok(None);
    }
    let template = if options.destination.is_some() || options.server.is_some() {
        Some(options.session_spec()?)
    } else {
        None
    };
    Ok(Some(crate::session::control::Control::new(
        std::env::current_dir()?,
        template,
        current_session.map(|runner| runner.spec().name.clone()),
    )?))
}

async fn create_saved_session(args: Vec<OsString>) -> crate::Result<()> {
    if args
        .first()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        println!(
            "Usage: ssmcp sessions create NAME [--cwd DIR] [--json] [connection options] USERNAME@SERVER\n\nCreates and starts a saved relay session through the running ssmcp service.\n  --cwd DIR           Workspace directory (default: current directory)\n  --json              Print the session record as JSON\n  --worker N          Start a background worker pool with N slots\n  --cpu-limit PERCENT  Linux CPU quota; 100% is one CPU\n  --memory-limit SIZE  Linux memory cap; e.g. 512MiB\n  --no-watchdog       Disable automatic reconnects (enabled by default)\n  --reconnect-delay N  Set the initial reconnect delay in seconds (default: 5)\n\nUSERNAME@SERVER selects the registered account. The device connects without logging in.\nSee ssmcp sessions --help for lifecycle commands."
        );
        return Ok(());
    }
    let mut args = args.into_iter();
    let name = args
        .next()
        .and_then(|value| value.into_string().ok())
        .ok_or(
            "usage: ssmcp sessions create NAME [--cwd DIR] [--json] [connection options] HOST",
        )?;
    let mut cwd = std::env::current_dir()?;
    let mut json_output = false;
    let mut connection = vec![OsString::from("--name"), OsString::from(&name)];
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--") => {
                connection.push(arg);
                connection.extend(args);
                break;
            }
            Some("--cwd") => cwd = PathBuf::from(args.next().ok_or("--cwd requires a directory")?).canonicalize()?,
            Some("--json") => json_output = true,
            Some("--name" | "--daemon" | "--list-tools") => return Err("sessions create takes its name before the connection options and starts a managed background session".into()),
            Some(flag) if connection_option_takes_value(flag) => {
                let value = args.next().ok_or_else(|| format!("{flag} requires a value"))?;
                connection.extend([arg, value]);
            }
            _ => connection.push(arg),
        }
    }
    let Some(mut options) = Options::parse_new(connection)? else {
        return Ok(());
    };
    if options.destination.is_some() {
        return Err("Use ssmcp sessions create NAME username@server for a relay session".into());
    }
    options.chat.validate_saved_input()?;
    options.resource_limits.require_background(true)?;
    apply_account(&mut options).await?;
    let mut spec = options.session_spec()?;
    spec.cwd = cwd;
    validate_session_spec(&spec)?;
    let result = crate::session::service::request(json!({"op":"create","spec":spec})).await?;
    if json_output {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        println!("Created session {name}. Attach: ssmcp attach {name}");
        println!(
            "Process: {} · Connection: {}",
            result["manager_state"].as_str().unwrap_or("starting"),
            result["connection_state"].as_str().unwrap_or("unknown")
        );
    }
    Ok(())
}

const MAX_WORKER_TOTAL: usize = 128;

fn worker_total_after_delta(total: usize, delta: i32) -> Result<usize, String> {
    total
        .checked_add_signed(delta as isize)
        .filter(|total| *total <= MAX_WORKER_TOTAL)
        .ok_or_else(|| format!("Worker target must stay between 0 and {MAX_WORKER_TOTAL}."))
}

fn worker_arguments(
    arguments: &[OsString],
    total: usize,
    child: bool,
    reset_chat: bool,
) -> Result<Vec<OsString>, String> {
    if total > MAX_WORKER_TOTAL || (child && total == 0) {
        return Err("invalid worker window size".into());
    }
    let mut result = Vec::with_capacity(arguments.len() + 3);
    let mut tail = Vec::new();
    let mut found = false;
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--") => {
                tail.push(argument.clone());
                tail.extend(arguments.cloned());
                break;
            }
            Some("--worker") => {
                arguments.next().ok_or("--worker requires a value")?;
                found = true;
                if total != 0 {
                    result.extend([argument.clone(), OsString::from(total.to_string())]);
                }
            }
            Some(value) if value.starts_with("--worker=") => {
                found = true;
                if total != 0 {
                    result.push(OsString::from(format!("--worker={total}")));
                }
            }
            Some("--worker-k") => {
                let value = arguments.next().ok_or("--worker-k requires a value")?;
                if total != 0 {
                    result.extend([argument.clone(), value.clone()]);
                }
            }
            Some(value) if value.starts_with("--worker-k=") => {
                if total != 0 {
                    result.push(argument.clone());
                }
            }
            Some(WORKER_WINDOW_CHILD_FLAG) => {}
            Some(value) if reset_chat && chat_io::takes_value(value) => {
                arguments.next().ok_or("chat option requires a value")?;
            }
            Some(value)
                if reset_chat
                    && value
                        .split_once('=')
                        .is_some_and(|(name, _)| chat_io::takes_value(name)) => {}
            Some(value) if connection_option_takes_value(value) => {
                result.push(argument.clone());
                result.push(
                    arguments
                        .next()
                        .ok_or("connection option requires a value")?
                        .clone(),
                );
            }
            _ => result.push(argument.clone()),
        }
    }
    if total != 0 && !found {
        result.extend([
            OsString::from("--worker"),
            OsString::from(total.to_string()),
        ]);
    }
    if child {
        result.push(OsString::from(WORKER_WINDOW_CHILD_FLAG));
    }
    result.extend(tail);
    Ok(result)
}

struct PendingStationRetirement {
    request_id: u64,
    slot: usize,
    confirming: bool,
    client_id: String,
    generation: String,
}

struct WorkerController {
    executable: PathBuf,
    arguments: Vec<OsString>,
    cwd: PathBuf,
    preserve_worker_agent: bool,
    target: worker_control::CountTarget,
    window: Option<worker_window::WindowChild>,
    launching: Option<JoinHandle<Result<worker_window::WindowChild, String>>>,
    pending: Option<(u64, usize)>,
    resize_progress: Option<(u64, worker_control::ResizeProgress)>,
    retirement: Option<PendingStationRetirement>,
}

impl WorkerController {
    fn new(options: &Options, arguments: &[OsString]) -> crate::Result<Self> {
        Ok(Self {
            executable: reload::installed_program()?.to_owned(),
            arguments: reload::connection_arguments(arguments.to_vec(), options, false)?,
            cwd: std::env::current_dir()?,
            preserve_worker_agent: options.worker.is_some(),
            target: worker_control::CountTarget::new(
                options.worker.map_or(0, |worker| worker.count),
            ),
            window: None,
            launching: None,
            pending: None,
            resize_progress: None,
            retirement: None,
        })
    }

    fn clear_retirement(&mut self) {
        self.retirement = None;
        terminal::cancel_worker_retirement();
    }

    fn retirement_pending(&mut self, snapshot: Option<&serde_json::Value>) -> bool {
        let Some(pending) = &self.retirement else {
            return false;
        };
        let Some(state) = snapshot else {
            return true;
        };
        let same_pool = state["client_id"].as_str() == Some(pending.client_id.as_str())
            && state["generation"].as_str() == Some(pending.generation.as_str());
        let receipt = &state["last_resize"];
        if same_pool && receipt["request_id"].as_u64() != Some(pending.request_id) {
            return true;
        }

        let pending = self.retirement.take().expect("pending station request");
        if same_pool
            && receipt["accepted"].as_bool() == Some(true)
            && let Some(actual) = state["desired_total"].as_u64()
        {
            // Preparing a station already lowers the child's target. Keep that
            // receipt so the subsequent confirmation is not mistaken for a resize.
            self.target.desired = actual as usize;
        }
        if !same_pool {
            terminal::cancel_worker_retirement();
            terminal::notice("Worker pool changed. Select the station again.");
        } else if receipt["accepted"].as_bool() != Some(true) {
            terminal::notice(
                receipt["error"]
                    .as_str()
                    .unwrap_or("Station retirement was rejected."),
            );
        } else if pending.confirming {
            terminal::notice(&format!("Worker #{:02} retired.", pending.slot + 1));
        } else if let Some(confirmation) =
            worker_control::Confirmation::from_preview(pending.request_id, pending.slot, state)
        {
            terminal::offer_worker_retirement(confirmation);
        } else {
            terminal::notice("Worker preview changed. Select the station again.");
        }
        false
    }

    fn request_station_retirement(
        &mut self,
        slot: usize,
        confirmation: Option<worker_control::Confirmation>,
        snapshot: Option<&serde_json::Value>,
    ) -> Result<(), String> {
        let state = snapshot.ok_or("No connected worker pool.")?;
        let window = self.window.as_ref().ok_or("No connected worker window.")?;
        let client_id = state["client_id"]
            .as_str()
            .ok_or("Worker window is reconnecting.")?;
        let generation = state["generation"]
            .as_str()
            .ok_or("Worker pool is reconnecting.")?;
        if state["stopping"] == true || state["closed"] == true {
            return Err("Worker pool is stopping.".into());
        }
        let confirming = confirmation.is_some();
        let request_id = match confirmation {
            Some(proof) if proof.slot == slot && proof.matches(state) => {
                window.confirm_retirement(slot, proof.request_id)?
            }
            Some(_) => return Err("That preview expired. Select the station again.".into()),
            None => window.prepare_retirement(slot)?,
        };
        self.retirement = Some(PendingStationRetirement {
            request_id,
            slot,
            confirming,
            client_id: client_id.to_owned(),
            generation: generation.to_owned(),
        });
        Ok(())
    }

    async fn poll(&mut self) {
        if self.launching.as_ref().is_some_and(JoinHandle::is_finished) {
            let launch = self
                .launching
                .take()
                .expect("finished worker window launch");
            match launch.await {
                Ok(Ok(window)) => {
                    self.window = Some(window);
                    terminal::notice("Worker window connected.");
                }
                result => {
                    let error = match result {
                        Ok(Err(error)) => error,
                        Err(error) => format!("worker window launch ended: {error}"),
                        Ok(Ok(_)) => unreachable!(),
                    };
                    self.target.desired = 0;
                    self.pending = None;
                    self.target.queued_from = None;
                    self.resize_progress = None;
                    terminal::notice(&format!("Could not open worker window: {error}"));
                }
            }
        }
        let transition = self.window.as_ref().map(|window| {
            // Read closed first: its release follows the final reload message.
            // A concurrently arriving reload is handled now or on the next poll.
            let closed = window.poll_closed();
            (closed, window.take_reload_request())
        });
        match transition {
            Some((Ok(_), true)) => {
                // The child sent this only after its old runtime was cleaned up.
                // Drop its owned handle before opening exactly one replacement.
                self.window = None;
                self.pending = None;
                self.target.queued_from = None;
                self.resize_progress = None;
                self.clear_retirement();
                terminal::notice("Reloading worker window; this chat session stays connected.");
                // Re-check parent stop intent on the next UI tick before launch.
                return;
            }
            Some((Ok(true), false)) => {
                self.window = None;
                self.pending = None;
                self.target.queued_from = None;
                self.resize_progress = None;
                self.clear_retirement();
                self.target.desired = 0;
                terminal::notice("Worker window closed; this chat session remains available.");
            }
            Some((Err(error), _)) => {
                self.window = None;
                self.pending = None;
                self.target.queued_from = None;
                self.resize_progress = None;
                self.clear_retirement();
                self.target.desired = 0;
                terminal::notice(&format!(
                    "Worker window: {error}. This chat session remains available."
                ));
            }
            _ => {}
        }

        let snapshot = self
            .window
            .as_ref()
            .and_then(|_| worker_window::linked_snapshot());
        if self.retirement_pending(snapshot.as_ref()) {
            return;
        }
        let progress = snapshot
            .as_ref()
            .and_then(worker_control::ResizeProgress::read);
        if let (Some(state), Some(progress)) = (snapshot.as_ref(), progress) {
            let receipt = &state["last_resize"];
            let receipt_id = receipt["request_id"].as_u64();
            if let (Some(client), Some(generation)) =
                (state["client_id"].as_str(), state["generation"].as_str())
                && self.target.observe_pool(client, generation)
            {
                if self.pending.is_some() || self.resize_progress.is_some() {
                    terminal::notice(
                        "Worker pool changed. Check /worker ls before requesting another count change.",
                    );
                }
                self.pending = None;
                self.resize_progress = None;
            }
            if let Some((id, target)) = self.pending
                && receipt_id == Some(id)
            {
                self.pending = None;
                if receipt["accepted"].as_bool() != Some(true) {
                    let error = receipt["error"]
                        .as_str()
                        .unwrap_or("worker resize was rejected");
                    terminal::notice(&format!("Worker target unchanged: {error}"));
                } else if target != progress.target {
                    terminal::notice(&format!(
                        "Worker target {target} was accepted. The pool now requests {}.",
                        progress.target
                    ));
                } else {
                    terminal::notice(&progress.notice());
                    self.resize_progress = (!progress.settled()).then_some((id, progress));
                }
            }
            if let Some((id, previous)) = self.resize_progress {
                if receipt_id != Some(id) || progress.target != previous.target {
                    self.resize_progress = None;
                } else if progress != previous {
                    terminal::notice(&progress.notice());
                    self.resize_progress = (!progress.settled()).then_some((id, progress));
                }
            }
            if self.pending.is_none()
                && let Err(error) = self.target.reconcile(progress.target)
            {
                terminal::notice(&error);
            }
        }

        // A bounded batch keeps input responsive even if another producer is busy.
        let previous_target = self.target.desired;
        for _ in 0..8 {
            let from_monitor = self.window.as_ref().and_then(|window| {
                snapshot
                    .as_ref()
                    .and_then(|state| window.take_monitor_delta(state))
            });
            let request = match from_monitor {
                Some(Ok(delta)) => worker_control::Request::Delta(delta),
                Some(Err(())) => {
                    if let Some(window) = &self.window {
                        let _ = window.reply_monitor_delta(Err(()));
                    }
                    continue;
                }
                None => {
                    let Some(request) = worker_control::take() else {
                        break;
                    };
                    request
                }
            };
            match request {
                worker_control::Request::Delta(delta) => {
                    let total = self.target.change(delta);
                    if from_monitor.is_some()
                        && let Some(window) = &self.window
                        && let Err(error) =
                            window.reply_monitor_delta(total.as_ref().copied().map_err(|_| ()))
                    {
                        terminal::notice(&format!(
                            "Could not acknowledge the worker request: {error}"
                        ));
                    }
                    if let Err(error) = total {
                        terminal::notice(&error);
                    }
                }
                worker_control::Request::Retire { slot, confirmation } => {
                    if self.pending.is_some()
                        || self.target.desired != previous_target
                        || snapshot
                            .as_ref()
                            .and_then(|state| state["desired_total"].as_u64())
                            .is_some_and(|target| target != self.target.desired as u64)
                    {
                        terminal::notice(
                            "A worker count change is pending. Select the station after its receipt.",
                        );
                    } else {
                        match self.request_station_retirement(slot, confirmation, snapshot.as_ref())
                        {
                            Ok(()) => return,
                            Err(error) => terminal::notice(&error),
                        }
                    }
                }
            }
        }

        if self.target.desired != previous_target
            && let Some(progress) = progress
            && (self.pending.is_some() || !progress.settled())
            && progress.target != self.target.desired
        {
            terminal::notice(&format!(
                "Worker target {} is queued. {}",
                self.target.desired,
                progress.notice()
            ));
        }

        if self.window.is_none() && self.launching.is_none() && self.target.desired != 0 {
            let arguments = match worker_arguments(
                &self.arguments,
                self.target.desired,
                true,
                !self.preserve_worker_agent,
            ) {
                Ok(arguments) => arguments,
                Err(error) => {
                    self.target.desired = 0;
                    terminal::notice(&error);
                    return;
                }
            };
            let executable = self.executable.clone();
            let cwd = self.cwd.clone();
            self.target.queued_from = None;
            self.launching = Some(tokio::task::spawn_blocking(move || {
                worker_window::launch(&executable, &arguments, &cwd)
            }));
            terminal::notice("Opening worker window.");
            return;
        }

        if let (Some(window), Some(state), Some(progress)) =
            (self.window.as_ref(), snapshot.as_ref(), progress)
            && self.target.queued_from.is_some()
            && self.pending.is_none()
            && progress.settled()
            && state["stopping"].as_bool() != Some(true)
            && state["closed"].as_bool() != Some(true)
        {
            self.target.queued_from = None;
            if progress.target != self.target.desired {
                match window.request_resize(self.target.desired) {
                    Ok(id) => self.pending = Some((id, self.target.desired)),
                    Err(error) => {
                        self.target.desired = progress.target;
                        terminal::notice(&format!("Could not change worker target: {error}"));
                    }
                }
            }
        }
    }
}

impl Drop for WorkerController {
    fn drop(&mut self) {
        self.clear_retirement();
        if let Some(launch) = self.launching.take() {
            // A blocking launch that already started owns its eventual result;
            // dropping the cancelled handle drops that WindowChild on completion.
            launch.abort();
        }
    }
}

fn connection_option_takes_value(option: &str) -> bool {
    chat_io::takes_value(option)
        || matches!(
            option,
            "--name"
                | "--load-harness"
                | "--worker"
                | "--worker-k"
                | "--server"
                | "--context"
                | "--username"
                | "--identity"
                | "--title"
                | "--allow"
                | "--context-root"
                | "--listen"
                | "--public-url"
                | "--portal"
                | "--reconnect-delay"
                | "--cpu-limit"
                | "--memory-limit"
                | "--log-format"
                | "--ui-config"
                | "--theme"
                | "--max-inline-output"
                | "-i"
                | "-p"
                | "-F"
                | "--shell"
                | "--tty"
        )
}

fn validate_destination(destination: &str) -> Result<(), String> {
    // Let OpenSSH resolve Host aliases and User from its own configuration.
    // An explicit user@host still takes precedence, just as it does with ssh.
    let host = if let Some((user, host)) = destination.split_once('@') {
        if user.is_empty()
            || user.len() > 64
            || user.starts_with('-')
            || !user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err("invalid SSH username".into());
        }
        host
    } else {
        destination
    };
    if host.is_empty()
        || host.len() > 253
        || host.starts_with('-')
        || !host.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':' | b'[' | b']')
        })
    {
        return Err("invalid SSH hostname or address".into());
    }
    Ok(())
}

async fn apply_account(options: &mut Options) -> crate::Result<()> {
    if options.is_local() {
        return Ok(());
    }
    if options.list_tools {
        return Ok(());
    }
    let server = account::resolve_server(options.server.as_deref())?;
    for principal in &options.allow {
        crate::server_endpoint::allow_handle_for_server(principal, &server)?;
    }
    if options.allow.is_empty() {
        let username = match options.username.take() {
            Some(name) => name,
            None => account::connection_username(&server)?,
        };
        options
            .allow
            .push(crate::server_endpoint::allow_principal(&username, &server)?);
        options.username = Some(username);
    }
    options.server = Some(server);
    Ok(())
}

fn tool_repository_arguments(args: &[OsString]) -> Option<&[OsString]> {
    let (command, arguments) = args.split_first()?;
    matches!(command.to_str(), Some("tool" | "tools")).then_some(arguments)
}

/// Read and validate literal startup defaults without mutating process-global
/// state. The CLI applies this plan before its async runtime or workers exist.
pub fn startup_environment() -> crate::Result<Vec<(OsString, OsString)>> {
    environment::startup()
}

pub async fn run() -> crate::Result<()> {
    if let Some(result) = crate::worker::child_entry().await {
        return result;
    }
    let mut args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if cfg!(target_os = "linux") && args.is_empty() {
        args.push("local".into());
    }
    if args.is_empty() {
        return Err(frontend::missing_target().into());
    }
    if matches!(
        args.first().and_then(|arg| arg.to_str()),
        Some("__frontend-run" | "__magisk-chat-frontend")
    ) {
        let [_, destination, instance] = args.as_slice() else {
            return Err("the frontend runner requires an explicit destination and instance".into());
        };
        use std::io::IsTerminal;
        if std::io::stdin().is_terminal() {
            return Err("the frontend core requires its owner's private input pipe".into());
        }
        crate::server_endpoint::parse_target(
            destination.to_str().ok_or("invalid frontend destination")?,
        )?;
        let instance = instance
            .to_str()
            .ok_or("invalid frontend instance")?
            .to_owned();
        // One anonymous stdin pipe belongs to the launching frontend. EOF also
        // wakes this process if the window crashes without running destructors.
        let (closed, lease) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            use std::io::Read;
            let _ = std::io::stdin().read(&mut [0u8; 1]);
            let _ = closed.send(());
        });
        let core = async {
            if args[0] == "__magisk-chat-frontend" {
                web_chat::run(
                    destination.to_str().ok_or("invalid chat destination")?,
                    instance,
                )
                .await
            } else {
                run_with_args(vec![destination.clone()], Some(instance)).await
            }
        };
        tokio::select! {
            result = core => return result,
            _ = lease => return Ok(()),
        }
    }
    run_with_args(args, None).await
}

async fn run_with_args(
    mut args: Vec<OsString>,
    frontend_instance: Option<String>,
) -> crate::Result<()> {
    #[cfg(target_os = "linux")]
    let activity_path = session_activity::owner_path();
    #[cfg(target_os = "android")]
    if args.first().is_some_and(|arg| arg == "__android_app") {
        args.remove(0);
        android_app::observe_app_pipe()?;
    }
    #[cfg(target_os = "android")]
    if args.first().is_some_and(|arg| arg == "__magisk") {
        return magisk::run(&args[1..]).await;
    }
    if let Some(request) = version::request(&args)? {
        print!("{}", version::render(request)?);
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "mcp")
        && args.get(1).is_some_and(|arg| arg == "install")
    {
        #[cfg(target_os = "linux")]
        return local::install::run(&args[1..]);
        #[cfg(not(target_os = "linux"))]
        return Err("ssmcp mcp install requires the Linux local MCP host".into());
    }
    if args.first().and_then(|arg| arg.to_str()) == Some("safety") {
        return crate::workspace::safety::run(&args[1..]).await;
    }
    if let Some(output) = paths::output(&args)? {
        print!("{output}");
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if args.first().map(OsString::as_os_str) == Some(std::ffi::OsStr::new("__local-relay")) {
        let code = match local::relay().await {
            Ok(()) => 0,
            Err(error) => {
                report_error(&error.to_string());
                1
            }
        };
        // Like __relay, this transport-only process may have a blocking stdin
        // reader when the host closes first. It owns no tool processes.
        std::process::exit(code);
    }
    if args.first().map(OsString::as_os_str) == Some(std::ffi::OsStr::new("__tty-view")) {
        let args = &args[1..];
        if args.len() != 2 {
            return Err("terminal viewer requires endpoint directory and slot".into());
        }
        let slot = args[1]
            .to_str()
            .and_then(|value| value.parse().ok())
            .ok_or("invalid observer slot")?;
        return crate::observer::viewer(std::path::Path::new(&args[0]), slot).await;
    }
    if args.first().map(OsString::as_os_str) == Some(std::ffi::OsStr::new("__relay")) {
        let code = match relay::run().await {
            Ok(()) => 0,
            Err(error) => {
                report_error(&error.to_string());
                i32::from(crate::session::frontend::RelayAdmissionDenial::exit_code_for(&error))
            }
        };
        // This transport child owns no native tools. Exit also ends Tokio's
        // blocking stdin reader when the remote WebSocket closes first.
        std::process::exit(code);
    }
    #[cfg(target_os = "linux")]
    if args.first().map(OsString::as_os_str) == Some(std::ffi::OsStr::new("__rsync-transport")) {
        return crate::rsync::transport_main().await;
    }
    if agent::dispatch(&args)? {
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "worktree") {
        #[cfg(unix)]
        {
            println!(
                "{}",
                crate::managed_worktrees::command(std::path::Path::new("."), &args[1..])?
            );
            return Ok(());
        }
        #[cfg(not(unix))]
        return Err("managed Git worktrees currently require Unix".into());
    }
    if args.first().is_some_and(|arg| arg == "cleanup") {
        let arguments = args
            .iter()
            .map(|arg| {
                arg.to_str()
                    .map(str::to_owned)
                    .ok_or("cleanup arguments must be valid UTF-8")
            })
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(output) =
            crate::managed_files::command::run(&arguments, std::path::Path::new("."))?
        {
            println!("{output}");
            return Ok(());
        }
    }
    if let Some(arguments) = tool_repository_arguments(&args) {
        return crate::tool_repository::run(arguments.to_vec()).await;
    }
    if args.first().is_some_and(|arg| arg == "update") {
        return update::run(args.into_iter().skip(1).collect()).await;
    }
    if args.first().is_some_and(|arg| arg == "overview") {
        return crate::session::overview::run(args.into_iter().skip(1).collect()).await;
    }
    if args.first().is_some_and(|arg| arg == "gui") {
        if args.len() == 1 {
            return frontend::desktop(None).await;
        }
        return crate::session::gui::run(args.into_iter().skip(1).collect()).await;
    }
    if args.first().is_some_and(|arg| arg == "ui") {
        return ui_command::run(args.into_iter().skip(1).collect()).await;
    }
    if args.first().is_some_and(|arg| arg == "007") {
        #[cfg(target_os = "linux")]
        return zero::dispatch(args.into_iter().skip(1).collect()).await;
        #[cfg(not(target_os = "linux"))]
        return Err("007 recovery mode currently requires Linux and systemd".into());
    }
    if args.first().is_some_and(|arg| arg == "controllers") {
        return controller_command::run(&args[1..]);
    }
    connection_context::normalize_args(&mut args)?;
    config::normalize_args(&mut args)?;
    if args.first().is_some_and(|arg| arg == "setup")
        && !args.get(1).is_some_and(|arg| arg == "browser")
    {
        return Err(
            "setup was removed; sign in on this device with ssmcp login USERNAME@SERVER".into(),
        );
    }
    if computer_control::dispatch(&args).await? {
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "setup")
        && args.get(1).is_some_and(|arg| arg == "browser")
    {
        return Err(
            "Browser setup is retired; use the standalone Zuse CLI. See ssmcp computer --help"
                .into(),
        );
    }
    if connection_context::dispatch(&args)? || config::dispatch(&args)? || trust::dispatch(&args)? {
        return Ok(());
    }
    if account::dispatch(&args).await? {
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "invite") {
        return Err("the invite subcommand was removed; redeem a device invitation with ssmcp join USERNAME@SERVER --token-stdin".into());
    }
    if args.first().is_some_and(|arg| arg == "service") {
        return crate::session::install::manage(args.into_iter().skip(1).collect()).await;
    }
    if args.first().is_some_and(|arg| arg == "sessions")
        && args.get(1).is_some_and(|arg| arg == "create")
    {
        return create_saved_session(args.into_iter().skip(2).collect()).await;
    }
    if args.first().is_some_and(|arg| arg == "sessions") {
        return crate::session::manage(args.into_iter().skip(1).collect()).await;
    }
    if frontend_instance.is_none() && !args.first().is_some_and(|arg| arg == "__session-run") {
        match frontend::parse(&mut args)? {
            #[cfg(target_os = "linux")]
            frontend::Launch::Desktop(_) | frontend::Launch::Web(_) if activity_path.is_some() => {
                return Err("the Omarchy widget requires a foreground terminal session".into());
            }
            frontend::Launch::Desktop(target) => return frontend::desktop(target).await,
            frontend::Launch::Web(target) => {
                return crate::session::gui::launch(target.as_deref()).await;
            }
            frontend::Launch::Tui => {}
        }
    }
    let mut service = if args.first().is_some_and(|arg| arg == "__session-run") {
        if args.len() != 2 {
            return Err("internal session runner requires exactly one session name".into());
        }
        let name = args[1].to_str().ok_or("session name must be UTF-8")?;
        let runner = crate::session::Runner::open(name)?;
        if runner.stop_requested() {
            runner.record("stopped", 0, None, None, None)?;
            return Ok(());
        }
        // Native service launchers already set the recorded working directory.
        // Startup PATH was prepared there before Tokio; changing cwd now would
        // silently bind its project bin to a different workspace.
        if std::env::current_dir()?.canonicalize()? != runner.spec().cwd.canonicalize()? {
            return Err("saved session was launched outside its recorded working directory; start it through ssmcp sessions or its configured service".into());
        }
        args = runner.spec().args.iter().map(OsString::from).collect();
        Some(runner)
    } else {
        None
    };
    let parsed = if let Some(runner) = &service {
        Options::parse_saved(runner.spec())?
    } else {
        Options::parse_new(args.clone())?
    };
    let Some(mut options) = parsed else {
        return Ok(());
    };
    #[cfg(target_os = "linux")]
    if let Some(path) = activity_path {
        if service.is_some() || options.daemon {
            return Err("the Omarchy widget requires a foreground terminal session".into());
        }
        options.activity = Some(session_activity::Activity::start(path));
    }
    options.frontend_owned = frontend_instance.is_some();
    options
        .resource_limits
        .require_background(service.is_some() || options.daemon)?;
    let mut worker_session = if options.worker_window_child {
        Some(worker_window::child_session()?)
    } else {
        None
    };
    if service.is_some() || options.daemon {
        if options.worker.is_some() && options.chat.input != chat_io::Input::None {
            return Err("background worker pools must disable chat input internally".into());
        }
        options.chat.validate_saved_input()?;
    }
    if options.destination.is_some() {
        return Err("SSH device connections have been removed. Use ssmcp username@server".into());
    }
    if options.is_local() {
        if service.is_some() {
            return Err("local mode requires a foreground session".into());
        }
    } else {
        apply_account(&mut options).await?;
    }
    if let Some(runner) = &service
        && (options.daemon
            || options.list_tools
            || options.watchdog != runner.spec().watchdog
            || options.reconnect_delay_secs != runner.spec().reconnect_delay_secs)
    {
        return Err("saved background session options do not match its manifest".into());
    }
    if options.daemon {
        let result = crate::session::start(options.session_spec()?).await?;
        use std::io::IsTerminal;
        if io::stdout().is_terminal() {
            let name = result
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("session");
            println!(
                "Started background session {name}. Check connection: ssmcp sessions status {name}"
            );
        } else {
            println!("{result}");
        }
        return Ok(());
    }
    if options.control_only {
        return control_only::run(&options, service.as_ref()).await;
    }
    let metadata_only = options.list_tools
        && options.harness.is_none()
        && options.tty.is_none()
        && options.shell.is_none();
    #[cfg(target_os = "linux")]
    if !metadata_only && let Err(error) = crate::session_budget::enter() {
        if let Some(runner) = &service {
            runner.record("disconnected", 0, None, None, Some(&error.to_string()))?;
        }
        return Err(error);
    }
    if !options.list_tools {
        let destination = match (&options.username, &options.server) {
            (Some(name), Some(server)) if options.resource_limits.is_empty() => {
                Some(crate::server_endpoint::allow_principal(name, server)?)
            }
            _ => None,
        };
        options.workbench = Some(Arc::new(crate::session::workbench::Workbench::new(
            std::env::current_dir()?,
            destination,
        )?));
    }
    // Remember the launch entry before the first connection or later updates.
    reload::installed_program()?;
    let mut ui = if service.is_some() || options.frontend_owned {
        ui::Ui::default()
    } else {
        ui::Ui::load(options.ui_config.as_deref())?
    };
    if let Some(format) = options.log_format {
        ui.log_format = format;
    }
    if let Some(theme) = options.theme {
        ui.theme = theme;
    }
    if let Some(limit) = options.max_inline_output {
        ui.max_inline_output = limit;
    }
    ui.timestamps |= options.timestamps;
    ui.color &= !options.no_color;
    if service.is_some() || options.frontend_owned {
        ui.dashboard = false;
        ui.color = false;
        ui.log_format = render::LogFormat::Jsonl;
        ui.show_raw_json = false;
    }
    let child_arguments = options.worker_window_arguments(&args);
    let interactive_dashboard = {
        use std::io::IsTerminal;
        ui.dashboard
            && ui.log_format != render::LogFormat::Jsonl
            && io::stdin().is_terminal()
            && io::stderr().is_terminal()
    };
    if child_arguments.is_some() && !interactive_dashboard {
        return Err("opening a worker window requires an interactive chat dashboard".into());
    }
    if interactive_dashboard
        && service.is_none()
        && !options.list_tools
        && !options.worker_window_child
        && options.chat.input == chat_io::Input::Terminal
    {
        let mut controller = WorkerController::new(&options, &args)?;
        if let Some(child_args) = child_arguments {
            controller.window = Some(worker_window::launch(
                &controller.executable,
                &child_args,
                &controller.cwd,
            )?);
            options.become_worker_controller();
            ui.layout = ui::Layout::Chat;
        }
        options.worker_window = Some(Mutex::new(controller));
    }
    interface::initialize_path(options.ui_config.as_deref());
    render::configure(ui.clone());
    if let Err(error) = context_memory::initialize() {
        render::status(
            "context",
            "Warning",
            &format!("Live context unavailable: {error}"),
        );
    }
    let mut foreground = if service.is_none() && !options.list_tools {
        match crate::session::overview::Registration::open_with_instance(
            options.metadata()?,
            frontend_instance,
        )
        .await
        {
            Ok(registration) => Some(registration),
            // A graphical owner has no interactive fallback. Its private endpoint is required.
            Err(error) if options.frontend_owned => return Err(error),
            Err(error) => {
                render::status(
                    "overview",
                    "Unavailable",
                    &format!("Local overview registration unavailable: {error}"),
                );
                None
            }
        }
    } else {
        None
    };
    let mut attachment = if let Some(runner) = &service {
        Some(crate::session::attach::serve(runner.directory().to_path_buf(), None).await?)
    } else {
        None
    };
    let mut interrupt = interrupt_signal()?;
    let mut terminate = options.termination_signal()?;
    if options.list_tools {
        let management = session_control(&options, service.as_ref())?;
        let startup = async {
            if metadata_only {
                Backend::for_discovery()
            } else {
                Backend::start_with_harness(
                    options.shell_preference()?,
                    options.tty.as_deref(),
                    options.harness.as_ref(),
                )
                .await
            }
        };
        let backend = tokio::select! {
            result = timeout(Duration::from_secs(120), startup) => result.map_err(|_| "local backend startup timed out")??,
            _ = interrupt.recv() => return Ok(()),
            _ = terminate.recv() => return Ok(()),
        };
        let backend = match Runtime::with_session_control(
            backend.clone(),
            std::env::current_dir()?,
            options.context_roots.clone(),
            management,
        )
        .and_then(|runtime| {
            // Offline discovery lists this binary's native tools. It has no
            // relay, queued requests or public-await display to negotiate.
            runtime.configure_timing(true, false)?;
            runtime.configure_chat(options.chat.input != chat_io::Input::None)?;
            runtime.enable_default_skill_sources()?;
            Ok(runtime)
        }) {
            Ok(runtime) => runtime,
            Err(error) => {
                backend.shutdown().await;
                return Err(error.into());
            }
        };
        let tools = tokio::select! {
            result = timeout(Duration::from_secs(180),async {
                if let Some(harness) = &options.harness { harness.activate(&backend).await?; }
                backend.wait_discovery().await;
                backend.tools().await
            }) => result.map_err(|_| "native tool discovery timed out".to_string()).and_then(|r|r),
            _ = interrupt.recv() => { backend.shutdown().await; return Ok(()); },
            _ = terminate.recv() => { backend.shutdown().await; return Ok(()); },
        };
        backend.shutdown().await;
        println!("{}", json!({"type":"shell","tools":tools?}));
        return Ok(());
    }
    if service.is_none() {
        match account::foreground_identity::Identity::for_client(
            &options,
            &std::env::current_dir()?,
        ) {
            Ok(identity) => options.foreground_identity = identity,
            Err(error) => render::status(
                "identity",
                "Warning",
                &format!("Project continuity unavailable: {error}"),
            ),
        }
    }
    let mut attempt = 0u64;
    let mut reconnect_failures = 0u32;
    loop {
        if options.worker_window_child && worker_window::child_stop_requested() {
            options.forget_foreground()?;
            return Ok(());
        }
        if let Some(runner) = &service
            && runner.stop_requested()
        {
            runner.record("stopped", attempt, None, None, None)?;
            return Ok(());
        }
        attempt = attempt.saturating_add(1);
        if let Some(runner) = &service {
            runner.record("starting", attempt, None, None, None)?;
        }
        let mut registered = false;
        let connection_started = tokio::time::Instant::now();
        let result = match connect(
            &options,
            &ui,
            service.as_ref(),
            attachment
                .as_ref()
                .or_else(|| foreground.as_ref().map(|value| value.handle())),
            attempt,
            &mut registered,
        )
        .await
        {
            Ok(ConnectionExit::Reload { mut restart }) => {
                // The ACK and broker receipt were sent before connect cleaned
                // up every old task. Stop wins over a reload arriving at exit.
                let stopped = tokio::select! {
                    biased;
                    _ = interrupt.recv() => true,
                    _ = terminate.recv() => true,
                    _ = std::future::ready(()) => service.as_ref().is_some_and(|runner| runner.stop_requested())
                        || (options.worker_window_child && worker_window::child_stop_requested()),
                };
                if stopped {
                    options.forget_foreground()?;
                    if let Some(runner) = &service {
                        runner.record("stopped", attempt, None, None, None)?;
                    }
                    return Ok(());
                }
                if options.worker_window_child {
                    // An attached child cannot re-use the one-shot parent
                    // handshake after exec. Its existing owner replaces it.
                    worker_window::child_request_reload()?;
                    return Ok(());
                }
                if let Some(runner) = &service {
                    runner.record("reconnecting", attempt, None, None, None)?;
                }
                // Windows waits for its replacement rather than exec'ing.
                // Release the old service lease before the new runner opens it.
                if let Some(handle) = attachment.take() {
                    handle.shutdown().await;
                }
                if let Some(registration) = foreground.take() {
                    registration.shutdown().await;
                }
                drop(service.take());
                if let Some(controller) = &options.worker_window {
                    let controller = controller.lock().await;
                    restart.set_worker_total(
                        controller.target.desired,
                        controller.preserve_worker_agent,
                    )?;
                }
                // exec does not run Rust destructors; stop this controller's child first.
                drop(options.worker_window.take());
                drop(worker_session.take());
                drop(options.foreground_identity.take());
                return restart.execute();
            }
            other => other,
        };
        if matches!(result, Ok(ConnectionExit::Stopped)) {
            options.forget_foreground()?;
            if let Some(runner) = &service {
                runner.record("stopped", attempt, None, None, None)?;
            }
            return Ok(());
        }
        let error = result.as_ref().err().map(ToString::to_string);
        if error.as_deref() == Some(relay::AUTH_EXPIRED) {
            options.forget_foreground()?;
        }
        if !watchdog_retries(options.watchdog, result.as_ref().err().map(Box::as_ref)) {
            if let Some(runner) = &service {
                runner.record("disconnected", attempt, None, None, error.as_deref())?;
            }
            return result.map(|_| ());
        }
        if registered && connection_started.elapsed() >= Duration::from_secs(150) {
            reconnect_failures = 0;
        }
        let mut jitter = [0];
        crate::platform::random_bytes(&mut jitter)?;
        let retry_delay =
            recovery::delay(options.reconnect_delay_secs, reconnect_failures, jitter[0]);
        reconnect_failures = reconnect_failures.saturating_add(1);
        let retry_seconds = retry_delay.as_millis().div_ceil(1000) as u64;
        if let Some(runner) = &service {
            if runner.stop_requested() {
                runner.record("stopped", attempt, None, None, None)?;
                return Ok(());
            }
            runner.record(
                "reconnecting",
                attempt,
                Some(retry_seconds),
                None,
                error.as_deref(),
            )?;
        }
        if let Some(error) = &error {
            report_error(error);
        }
        render::status(
            "watchdog",
            "Progress",
            &format!(
                "Disconnected; retrying in {}s (attempt {}). Stop with Ctrl-C or ssmcp sessions stop NAME.",
                retry_seconds,
                attempt.saturating_add(1)
            ),
        );
        tokio::select! {
            _ = tokio::time::sleep(retry_delay) => {},
            _ = worker_parent_stopped(&options) => return options.forget_foreground(),
            _ = interrupt.recv() => {
                if let Some(runner) = &service { runner.record("stopped", attempt, None, None, None)?; }
                return options.forget_foreground();
            },
            _ = terminate.recv() => {
                if let Some(runner) = &service { runner.record("stopped", attempt, None, None, None)?; }
                return options.forget_foreground();
            },
        }
    }
}

async fn worker_parent_stopped(options: &Options) {
    if !options.worker_window_child {
        std::future::pending::<()>().await;
    }
    while !worker_window::child_stop_requested() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn worker_monitor_closed() -> crate::Error {
    Box::new(relay::PermanentFailure(
        "worker monitor closed; stopping its owned execution slots".into(),
    ))
}

pub(crate) fn watchdog_retries(
    enabled: bool,
    error: Option<&(dyn std::error::Error + Send + Sync + 'static)>,
) -> bool {
    enabled
        && error.is_none_or(|error| {
            !error.is::<UnsupportedWireProtocol>()
                && !error.is::<relay::PermanentFailure>()
                && !error.is::<ControllerApprovalRequired>()
                && !error.is::<crate::session::frontend::RelayAdmissionDenial>()
        })
}

enum ConnectionExit {
    Stopped,
    Disconnected,
    Reload { restart: reload::Restart },
}

const UNSUPPORTED_WIRE_PROTOCOL: &str = "unsupported ssmcp wire protocol";

#[derive(Debug)]
struct UnsupportedWireProtocol;

impl std::fmt::Display for UnsupportedWireProtocol {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{UNSUPPORTED_WIRE_PROTOCOL}: gateway rejected wire protocol {VERSION}; update ssmcp and ssmcpd; older protocol versions are not supported"
        )
    }
}

impl std::error::Error for UnsupportedWireProtocol {}

struct RegisteredTransport {
    process: Child,
    transport_kind: TransportKind,
    stderr_pump: Option<TransportStderr>,
    writer: tokio::process::ChildStdin,
    reader: BufReader<ChildStdout>,
    ready: (String, String, u64, String),
    access_supported: bool,
    messaging_supported: bool,
    chat_disabled_acknowledged: bool,
    worker_dreaming: bool,
    git_tracking: bool,
    repository_events: bool,
    worker_activity: bool,
    time_observation_supported: bool,
    wait_display_version: Option<crate::wire::wait_display::Version>,
    openai_context_supported: bool,
    project_continuity: bool,
    peer_ports: Option<&'static str>,
    version_notice: Option<crate::wire::versions::Notice>,
}

impl RegisteredTransport {
    async fn require_allow_access(&mut self, allow: &[String]) -> crate::Result<()> {
        if !self.access_supported && !allow.is_empty() {
            stop_registration(
                &mut self.process,
                &mut self.stderr_pump,
                self.transport_kind,
            )
            .await?;
            return Err(Box::new(relay::PermanentFailure(
                "server did not acknowledge account access controls; update ssmcpd before using /allow".into()
            )));
        }
        Ok(())
    }
}

// A replacement transport must not start until the rejected transport process and its
// reader task are gone. No local backend or input binding exists at this stage.
async fn stop_registration(
    process: &mut Child,
    stderr_pump: &mut Option<TransportStderr>,
    transport_kind: TransportKind,
) -> crate::Result<()> {
    let _ = process.start_kill();
    let reaped = timeout(Duration::from_secs(10), process.wait()).await;
    if let Some(pump) = stderr_pump {
        pump.0.abort();
        let _ = (&mut pump.0).await;
    }
    reaped.map_err(|_| {
        format!(
            "{} process did not terminate before registration cleanup",
            transport_kind.label()
        )
    })??;
    Ok(())
}

async fn admit_controller<R, W>(
    reader: &mut R,
    writer: &mut W,
    server: &str,
    allow: &[String],
) -> crate::Result<()>
where
    R: tokio::io::AsyncBufRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let [principal] = allow else {
        return Err(Box::new(relay::PermanentFailure(
            "device admission requires one named account; approve additional controllers locally"
                .into(),
        )));
    };
    write_frame(
        writer,
        &Frame::ResolveController {
            id: 0,
            principal: principal.clone(),
        },
    )
    .await?;
    let frame = read_frame(reader).await?;
    let (provider, subject) = match frame {
        Some(Frame::ResolvedController {
            id: 0,
            principal: resolved,
            provider,
            subject,
        }) if &resolved == principal => (provider, subject),
        Some(Frame::Reject { message }) => {
            return Err(Box::new(relay::PermanentFailure(format!(
                "relay rejected controller admission: {message}"
            ))));
        }
        None => {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "relay {server} closed before the controller admission reply; \
                     verify the server runs an ssmcpd version with device controller admission"
                ),
            )
            .into());
        }
        Some(_) => {
            return Err(Box::new(relay::PermanentFailure(
                "the relay must support device controller admission; update ssmcpd".into(),
            )));
        }
    };
    authorize_proposal(server, principal, &provider, &subject)
}

#[derive(Debug)]
struct ControllerApprovalRequired(String);

impl std::fmt::Display for ControllerApprovalRequired {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ControllerApprovalRequired {}

fn authorize_proposal(
    server: &str,
    principal: &str,
    provider: &str,
    subject: &str,
) -> crate::Result<()> {
    let handle = crate::server_endpoint::allow_handle_for_server(principal, server)
        .map_err(|error| relay::PermanentFailure(error.to_string()))?;
    let decision = controller_accounts::admit_resolved_target(server, provider, subject, &handle)
        .map_err(|error| relay::PermanentFailure(error.to_string()))?;
    if !decision.permits_target() {
        let principal = crate::server_endpoint::allow_principal(&handle, server)?;
        let target = if principal.contains('[') {
            format!("\"{principal}\"")
        } else {
            principal
        };
        let command = format!("ssmcp controllers approve {target}");
        let mut message = String::new();
        zi18n::format_to(
            &mut message,
            terminal::locale::text("controllers.approval_required"),
            &[zi18n::Argument::new("command", &command)],
        )?;
        return Err(ControllerApprovalRequired(message).into());
    }
    Ok(())
}

async fn register_transport(
    transport_kind: TransportKind,
    admission_server: Option<&str>,
    metadata: &ClientMetadata,
    registered: &mut bool,
    mut command: impl FnMut() -> Command,
    cancelled: impl std::future::Future<Output = ()>,
    deadline: Duration,
) -> crate::Result<Option<RegisteredTransport>> {
    tokio::pin!(cancelled);
    tokio::select! {
        biased;
        _ = &mut cancelled => return Ok(None),
        _ = std::future::ready(()) => {},
    }
    let mut transport_command = command();
    let frontend_status = matches!(transport_kind, TransportKind::Relay)
        && transport_command
            .as_std()
            .get_envs()
            .any(|(k, v)| k == relay::FRONTEND_STATUS_ENV && v == Some(std::ffi::OsStr::new("1")));
    let timing_offer = relay::timing_offer(&transport_command);
    let durable_wait_offer = relay::durable_wait_display_offer(&transport_command);
    let peer_offer = relay::peer_ports_offer(&transport_command);
    let openai_context_offer = relay::offers(&transport_command, crate::wire::openai::CAPABILITY);
    let git_tracking_offer =
        relay::offers(&transport_command, crate::wire::GIT_TRACKING_CAPABILITY);
    let repository_events_offer = relay::offers(
        &transport_command,
        crate::wire::repository_events::CAPABILITY,
    );
    let worker_activity_offer =
        relay::offers(&transport_command, crate::wire::WORKER_ACTIVITY_CAPABILITY);
    let worker_dreaming_offer =
        relay::offers(&transport_command, crate::wire::WORKER_DREAMING_CAPABILITY);
    let mut process = transport_command.spawn().map_err(|error| {
        format!(
            "could not start {} process: {error}",
            transport_kind.label()
        )
    })?;
    let mut stderr_pump = process.stderr.take().map(|mut stderr| {
        TransportStderr(tokio::spawn(async move {
            let mut bytes = [0u8; 4096];
            while let Ok(count) = stderr.read(&mut bytes).await {
                if count == 0 {
                    break;
                }
                render::event(
                    transport_kind.event_source(),
                    &json!({"stderr":String::from_utf8_lossy(&bytes[..count])}),
                );
            }
        }))
    });
    let mut writer = process
        .stdin
        .take()
        .ok_or_else(|| format!("{} stdin unavailable", transport_kind.label()))?;
    let mut reader = BufReader::new(
        process
            .stdout
            .take()
            .ok_or_else(|| format!("{} stdout unavailable", transport_kind.label()))?,
    );
    if let Some(server) = admission_server {
        let decision = tokio::select! {
            result = timeout(deadline, admit_controller(&mut reader, &mut writer, server, &metadata.allow)) => {
                result.map_err(|_| transport_kind.registration_timeout().into()).and_then(|r| r)
            }
            _ = &mut cancelled => {
                stop_registration(&mut process, &mut stderr_pump, transport_kind).await?;
                return Ok(None);
            }
        };
        if let Err(error) = decision {
            // The opted-in helper exits without writing a frame on HTTP 402.
            // Give it time to be reaped before ordinary registration cleanup
            // kills it. An arbitrary Reject frame never qualifies.
            let quota = frontend_status
                && error.downcast_ref::<io::Error>().is_some_and(|e| {
                    matches!(
                        e.kind(),
                        io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::BrokenPipe
                            | io::ErrorKind::ConnectionReset
                    )
                })
                && matches!(
                    timeout(Duration::from_secs(1), process.wait()).await,
                    Ok(Ok(status)) if crate::session::frontend::RelayAdmissionDenial::from_exit(&status) == Some(crate::session::frontend::RelayAdmissionDenial::TrafficQuotaExceeded)
                );
            stop_registration(&mut process, &mut stderr_pump, transport_kind).await?;
            if quota {
                return Err(Box::new(
                    crate::session::frontend::RelayAdmissionDenial::TrafficQuotaExceeded,
                ));
            }
            return Err(error);
        }
    }
    if let Err(error) = write_frame(
        &mut writer,
        &Frame::Hello {
            version: VERSION,
            mode: Mode::Shell,
            metadata: metadata.clone(),
        },
    )
    .await
    {
        stop_registration(&mut process, &mut stderr_pump, transport_kind).await?;
        return Err(error.into());
    }
    let response = tokio::select! {
        result = timeout(deadline, read_frame(&mut reader)) => {
            result.map_err(|_| transport_kind.registration_timeout())
                .and_then(|frame| frame)
        },
        _ = &mut cancelled => {
            stop_registration(&mut process, &mut stderr_pump, transport_kind).await?;
            return Ok(None);
        },
    };
    let response = match response {
        Ok(frame) => frame,
        Err(error) => {
            stop_registration(&mut process, &mut stderr_pump, transport_kind).await?;
            return Err(error.into());
        }
    };
    let ready = match response {
        Some(Frame::Ready {
            url,
            login_code,
            login_expires_in,
            client_id,
            capabilities,
            version_notice,
        }) => (
            (url, login_code, login_expires_in, client_id),
            capabilities
                .iter()
                .any(|capability| capability == crate::wire::SESSION_ACCESS_CAPABILITY),
            capabilities
                .iter()
                .any(|capability| capability == crate::wire::messages::CAPABILITY),
            version_notice.filter(|notice| {
                capabilities
                    .iter()
                    .any(|capability| capability == crate::wire::versions::CAPABILITY)
                    && notice.valid()
            }),
            relay::negotiated_timing(timing_offer, &capabilities).0,
            relay::negotiated_wait_display(timing_offer.1, durable_wait_offer, &capabilities),
            relay::negotiated_peer_ports(peer_offer, &capabilities),
            worker_activity_offer
                && capabilities
                    .iter()
                    .any(|v| v == crate::wire::WORKER_ACTIVITY_CAPABILITY)
                && capabilities
                    .iter()
                    .any(|v| v == crate::wire::CHAT_DISABLED_CAPABILITY)
                && capabilities
                    .iter()
                    .any(|v| v == crate::wire::CONTROL_ATTRIBUTION_CAPABILITY),
            worker_dreaming_offer
                && capabilities
                    .iter()
                    .any(|capability| capability == crate::wire::WORKER_DREAMING_CAPABILITY)
                && capabilities
                    .iter()
                    .any(|capability| capability == crate::wire::CHAT_DISABLED_CAPABILITY),
            capabilities
                .iter()
                .any(|cap| cap == crate::wire::project_continuity::CAPABILITY),
            git_tracking_offer
                && capabilities
                    .iter()
                    .any(|cap| cap == crate::wire::GIT_TRACKING_CAPABILITY),
            repository_events_offer
                && capabilities
                    .iter()
                    .any(|cap| cap == crate::wire::repository_events::CAPABILITY),
            openai_context_offer
                && capabilities
                    .iter()
                    .any(|capability| capability == crate::wire::openai::CAPABILITY),
            capabilities
                .iter()
                .any(|capability| capability == crate::wire::CHAT_DISABLED_CAPABILITY),
        ),
        Some(Frame::Reject { message }) => {
            stop_registration(&mut process, &mut stderr_pump, transport_kind).await?;
            if frontend_status
                && admission_server.is_some()
                && message
                    == "online_session_limit: free accounts can have one online session at a time"
            {
                return Err(Box::new(
                    crate::session::frontend::RelayAdmissionDenial::OnlineSessionLimit,
                ));
            }
            // Only a parsed registration rejection is terminal for the protocol.
            // Stderr, EOF, timeouts and unrelated authorization errors stay distinct.
            if message == UNSUPPORTED_WIRE_PROTOCOL
                || message.starts_with(&format!("{UNSUPPORTED_WIRE_PROTOCOL};"))
            {
                return Err(UnsupportedWireProtocol.into());
            }
            return Err(relay::failure(message));
        }
        None => {
            stop_registration(&mut process, &mut stderr_pump, transport_kind).await?;
            return Err(format!(
                "{} disconnected before registration; check the connection and preceding {} error",
                transport_kind.label(),
                transport_kind.event_source()
            )
            .into());
        }
        _ => {
            stop_registration(&mut process, &mut stderr_pump, transport_kind).await?;
            return Err(format!(
                "{} received an unexpected registration response",
                transport_kind.label()
            )
            .into());
        }
    };
    *registered = true;
    let (
        ready,
        access_supported,
        messaging_supported,
        version_notice,
        time_observation_supported,
        wait_display_version,
        peer_ports,
        worker_activity,
        worker_dreaming,
        project_continuity,
        git_tracking,
        repository_events,
        openai_context_supported,
        chat_disabled_acknowledged,
    ) = ready;
    let github_auth = !metadata.allow.is_empty();
    if github_auth && (!ready.1.is_empty() || ready.2 != 0) {
        stop_registration(&mut process, &mut stderr_pump, transport_kind).await?;
        return Err("server did not acknowledge the explicit account allow policy; upgrade ssmcpd before connecting".into());
    }
    if !github_auth && (ready.1.is_empty() || ready.2 == 0) {
        stop_registration(&mut process, &mut stderr_pump, transport_kind).await?;
        return Err("server returned no account access policy for this connection; use ssmcp username@relay-server".into());
    }
    Ok(Some(RegisteredTransport {
        process,
        transport_kind,
        stderr_pump,
        writer,
        reader,
        ready,
        access_supported,
        messaging_supported,
        worker_activity,
        worker_dreaming,
        git_tracking,
        repository_events,
        chat_disabled_acknowledged,
        time_observation_supported,
        wait_display_version,
        peer_ports,
        project_continuity,
        openai_context_supported,
        version_notice,
    }))
}

async fn send_steering(
    writer: &Arc<Mutex<tokio::process::ChildStdin>>,
    id: u64,
    backend: &Runtime,
) -> crate::Result<()> {
    let Some(command) = steering::pending_command(id) else {
        return Ok(());
    };
    let command = if let crate::wire::SteeringCommand::Publish { text, .. } = &command
        && steering::needs_preparation(id)
    {
        let prepared = match timeout(Duration::from_secs(5), backend.prepare_references(text)).await {
            Ok(Ok(prepared)) => steering::prepare_publish(id, prepared),
            Ok(Err(error)) => Err(error),
            Err(_) => Err("Preparing the file or skill references timed out. The request was not sent; review the retained draft and retry.".into()),
        };
        match prepared {
            Ok(Some(command)) => command,
            Ok(None) => return Ok(()),
            Err(error) => {
                steering::fail_unsent(id, &error);
                terminal::notice(&error);
                return Ok(());
            }
        }
    } else {
        command
    };
    timeout(Duration::from_secs(10), async {
        let mut writer = writer.lock().await;
        // Preparation and lock acquisition cannot consume the reply deadline.
        // A cancelled or superseded request must never reach the wire.
        if !steering::sent(id) {
            return Ok(());
        }
        write_frame(&mut *writer, &Frame::Steering { id, command }).await
    })
    .await
    .map_err(|_| "request queue write timed out")??;
    Ok(())
}

fn valid_worker_member(id: &str) -> bool {
    id.strip_prefix("agent_").is_some_and(|suffix| {
        suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn apply_worker_activity(members: Vec<crate::wire::WorkerMemberActivity>) -> Result<(), String> {
    if members.len() > crate::wire::MAX_COLLAB_MEMBERS {
        return Err("worker activity roster too large".into());
    }
    let mut activity = std::collections::BTreeMap::new();
    for member in members {
        if !valid_worker_member(&member.agent_id) {
            return Err("invalid worker activity member".into());
        }
        if activity.insert(member.agent_id.clone(), member).is_some() {
            return Err("duplicate worker activity member".into());
        }
    }
    crate::worker::set_member_activity(activity);
    Ok(())
}

fn apply_worker_dreaming(members: Vec<String>) -> Result<(), String> {
    if members.len() > crate::wire::MAX_COLLAB_MEMBERS
        || members.iter().any(|id| !valid_worker_member(id))
    {
        return Err("invalid worker Dreaming roster".into());
    }
    crate::worker::set_dreaming_members(members);
    Ok(())
}

/// Freeze mutations and reclaim queued requests before tearing down their room.
/// Delivery can win a takeback race; those requests remain delivered and never replay.
async fn reclaim_steering(
    incoming: &mut Incoming,
    writer: &Arc<Mutex<tokio::process::ChildStdin>>,
    commands: &mut mpsc::Receiver<steering::Transport>,
    backend: &Runtime,
    worker_dreaming: bool,
    worker_activity: bool,
) -> crate::Result<()> {
    steering::begin_reload()?;
    timeout(Duration::from_secs(15), async {
        loop {
            if steering::reload_ready()? { return Ok::<(), crate::Error>(()); }
            tokio::select! {
                command = commands.recv() => match command {
                    Some(steering::Transport::Wire { id, .. }) => send_steering(writer, id, backend).await?,
                    Some(steering::Transport::Reload) => {},
                    None => return Err("client control channel ended while preparing reload".into()),
                },
                frame = incoming.frames.recv() => match frame {
                    Some(Ok(Some(Frame::SteeringReply { id, result }))) => steering::reply(id, result)?,
                    Some(Ok(Some(Frame::MessagesReply { id, result }))) => messaging::reply(id, result),
                    Some(Ok(Some(Frame::AccessReply { id, result }))) => access::reply(id, result),
                    Some(Ok(Some(Frame::CodeModeFinished { completion }))) => backend.code_mode_finished(completion)?,
                    Some(Ok(Some(Frame::WaitDisplay { snapshot }))) => backend.wait_display(snapshot)?,
                    Some(Ok(Some(Frame::WorkerDreaming { members }))) if worker_dreaming => apply_worker_dreaming(members)?,
                    Some(Ok(Some(Frame::WorkerActivity { members }))) if worker_activity => apply_worker_activity(members)?,
                    Some(Ok(Some(Frame::Call { id, .. } | Frame::LocalTaskCall { id, .. }))) => {
                        let mut writer = writer.lock().await;
                        write_frame(&mut *writer, &Frame::Reply { id, result: Err("client reload is preparing; refresh clients after reconnection".into()) }).await?;
                    },
                    Some(Ok(Some(Frame::Reject { message }))) => return Err(message.into()),
                    Some(Err(error)) => return Err(error.into()),
                    _ => return Err("connection ended while preserving queued requests".into()),
                }
            }
        }
    }).await.map_err(|_| "queued requests could not be reclaimed in time; client remains running")?
}

enum Transport<'a> {
    Account {
        server: &'a str,
    },
    #[cfg(target_os = "linux")]
    Local(&'a local::Host),
}

impl Transport<'_> {
    fn kind(&self) -> TransportKind {
        match self {
            Self::Account { .. } => TransportKind::Relay,
            #[cfg(target_os = "linux")]
            Self::Local(_) => TransportKind::Local,
        }
    }

    fn timing_support(
        &self,
        acknowledged: (bool, Option<crate::wire::wait_display::Version>),
    ) -> (bool, Option<crate::wire::wait_display::Version>) {
        match self {
            Self::Account { .. } => acknowledged,
            // The private host and native runtime are compiled into this same
            // process, including the passive time-only delivery policy. Local
            // OAuth still has no account identity for public typed awaits.
            #[cfg(target_os = "linux")]
            Self::Local(_) => (true, None),
        }
    }

    fn command(&self, executable: &std::path::Path) -> Command {
        match self {
            Self::Account { server } => relay::command(executable, server),
            #[cfg(target_os = "linux")]
            Self::Local(host) => host.command(executable),
        }
    }

    fn report_connecting(&self) {
        match self {
            Self::Account { server, .. } => render::status(
                "https",
                "Progress",
                &format!("Connecting to {server} with an explicit account allow list"),
            ),
            #[cfg(target_os = "linux")]
            Self::Local(host) => {
                render::status(
                    "local",
                    "Progress",
                    &format!(
                        "Starting local MCP at {} with private OS-user transport",
                        host.origin
                    ),
                );
                if let Some(path) = &host.socket {
                    render::status(
                        "socket",
                        "Info",
                        &format!("MCP HTTP socket: {}", path.display()),
                    );
                }
            }
        }
    }

    fn start_display(
        &self,
        ui: &ui::Ui,
        cwd: &str,
        title: Option<&str>,
        url: &str,
        worker: bool,
    ) -> io::Result<Option<terminal::Session>> {
        if worker {
            return terminal::Session::start_worker(
                ui,
                cwd,
                title,
                Some(url),
                matches!(self, Self::Account { .. }),
            );
        }
        match self {
            Self::Account { .. } => terminal::Session::start(ui, cwd, title, Some(url)),
            #[cfg(target_os = "linux")]
            Self::Local(_) => terminal::Session::start_local(ui, cwd, title, Some(url)),
        }
    }
}

async fn connect(
    options: &Options,
    ui: &ui::Ui,
    service: Option<&crate::session::Runner>,
    attachment: Option<&crate::session::attach::Handle>,
    attempt: u64,
    registered: &mut bool,
) -> crate::Result<ConnectionExit> {
    #[cfg(target_os = "linux")]
    if let Some(settings) = &options.local {
        let host = local::Host::start(
            settings,
            options.worker.is_some() || options.chat.input == chat_io::Input::None,
        )
        .await?;
        let result = connect_inner(
            options,
            ui,
            service,
            attachment,
            attempt,
            registered,
            Transport::Local(&host),
        )
        .await;
        // Complete cleanup before /reload can replace this process or the
        // watchdog begins a new connection with a new one-use authorization.
        host.shutdown().await;
        return result;
    }
    let server = options
        .server
        .as_deref()
        .ok_or("a relay server is required")?;
    let name = options
        .username
        .as_deref()
        .ok_or("device login requires USERNAME@SERVER")?;
    let interactive = service.is_none()
        && !options.daemon
        && !options.worker_window_child
        && !options.frontend_owned
        && std::io::IsTerminal::is_terminal(&std::io::stdin());
    account::managed::ensure(name, server, interactive)
        .await
        .map_err(|e| relay::PermanentFailure(e.to_string()))?;
    connect_inner(
        options,
        ui,
        service,
        attachment,
        attempt,
        registered,
        Transport::Account { server },
    )
    .await
}

/// Keep an oversized native result off the wire without losing a host reminder.
/// The callback only cancels the reservation carried by this rejected reply.
pub(crate) fn bounded_native_reply(
    result: Result<serde_json::Value, String>,
    restore_reminder: impl FnOnce(&serde_json::Value),
) -> Result<serde_json::Value, String> {
    if serde_json::to_vec(&result).map_or(true, |bytes| bytes.len() + 256 > MAX_FRAME) {
        if let Ok(value) = &result
            && let Some(reminder) = value
                .get("_meta")
                .and_then(|meta| meta.get(interface::tool_summary::META_KEY))
        {
            restore_reminder(reminder);
        }
        Err("native call finished but its result exceeds the 4 MiB bridge frame limit; do not blindly repeat a mutating call, inspect native state or request a smaller output page".into())
    } else {
        result
    }
}

async fn join_managed_file_cleanup(task: &mut JoinHandle<()>) {
    if let Err(error) = task.await {
        render::status(
            "cleanup",
            "Warning",
            &format!("Managed-file cleanup task failed: {error}"),
        );
    }
}

async fn periodic_managed_file_cleanup(
    task: &mut JoinHandle<()>,
    start: impl FnOnce() -> JoinHandle<()>,
) {
    // A slow scan owns its slot until it has finished and been joined.
    if task.is_finished() {
        join_managed_file_cleanup(task).await;
        *task = start();
    }
}

async fn connect_inner(
    options: &Options,
    ui: &ui::Ui,
    service: Option<&crate::session::Runner>,
    attachment: Option<&crate::session::attach::Handle>,
    attempt: u64,
    registered: &mut bool,
    transport: Transport<'_>,
) -> crate::Result<ConnectionExit> {
    let management = session_control(options, service)?;
    let mut interrupt = interrupt_signal()?;
    let mut terminate = {
        let signal = options.termination_signal()?;
        #[cfg(all(test, unix))]
        {
            output_expiry_fixture::StopSignal::new(signal)
        }
        #[cfg(not(all(test, unix)))]
        {
            signal
        }
    };
    let restart = reload::Restart::capture(options, service.is_some())?;
    let metadata = options.metadata()?;
    let executable = reload::installed_program()?.to_owned();
    #[cfg(all(test, unix))]
    let executable = output_expiry_fixture::transport_executable(executable)?;
    if let (Some(username), Some(server)) = (&options.username, &options.server) {
        let principal = crate::server_endpoint::allow_principal(username, server)?;
        render::status(
            "account",
            "Progress",
            &format!("Connecting to account {principal}"),
        );
    } else {
        transport.report_connecting();
    }
    let cancelled = async {
        tokio::select! {
            _ = interrupt.recv() => {},
            _ = terminate.recv() => {},
            _ = worker_parent_stopped(options) => {},
        }
    };
    let mut metric_channel = None;
    let chat_enabled = options.chat_enabled();
    let admission_server = match &transport {
        Transport::Account { server } => Some(*server),
        #[cfg(target_os = "linux")]
        Transport::Local(_) => None,
    };
    let registration = register_transport(
        transport.kind(),
        admission_server,
        &metadata,
        registered,
        || {
            let mut command = transport.command(&executable);
            if let Some(name) = options.username.as_deref()
                && matches!(&transport, Transport::Account { .. })
            {
                command.env(relay::DEVICE_USER_ENV, name);
            }
            if options.frontend_owned && matches!(&transport, Transport::Account { .. }) {
                command.env(relay::FRONTEND_STATUS_ENV, "1");
            }
            if options.foreground_identity.is_some() {
                command.env(relay::PROJECT_OFFER_ENV, "1");
            }
            if options.worker.is_none() && matches!(&transport, Transport::Account { .. }) {
                relay::offer_repository_events(&mut command);
            }
            if !chat_enabled && matches!(&transport, Transport::Account { .. }) {
                let remote_pool =
                    options.worker.is_some() && options.chat.agent == chat_io::Agent::Remote;
                relay::offer_chat_disabled(&mut command, remote_pool);
            }
            if matches!(&transport, Transport::Account { .. })
                && ui.dashboard
                && ui.log_format != render::LogFormat::Jsonl
            {
                metric_channel = link_metrics::prepare(&mut command);
            }
            command
        },
        cancelled,
        Duration::from_secs(120),
    )
    .await?;
    let Some(mut registration) = registration else {
        return Ok(ConnectionExit::Stopped);
    };
    registration.require_allow_access(&metadata.allow).await?;
    if chat_enabled == registration.chat_disabled_acknowledged {
        stop_registration(
            &mut registration.process,
            &mut registration.stderr_pump,
            registration.transport_kind,
        )
        .await?;
        return Err(Box::new(relay::PermanentFailure(if chat_enabled {
            "relay disabled human chat without a matching local request".into()
        } else if options.worker.is_some() {
            "worker mode requires a relay that acknowledges disabled human chat".into()
        } else {
            "--input none requires a relay that acknowledges disabled human chat".into()
        })));
    }
    let project_identity = options.foreground_identity.as_ref();
    if let Some(identity) = project_identity {
        let client_id = &registration.ready.3;
        if registration.project_continuity {
            let origin = options
                .server
                .as_deref()
                .ok_or("missing project proof origin")?;
            let previous = identity.replace_previous(Some(client_id))?;
            let proof = crate::wire::project_continuity::Proof::sign(
                &identity.signing_key,
                origin,
                client_id,
                previous.as_deref(),
            )?;
            write_frame(&mut registration.writer, &Frame::ProjectProof { proof }).await?;
        } else {
            identity.replace_previous(None)?;
        }
    }
    let RegisteredTransport {
        mut process,
        transport_kind,
        stderr_pump: _stderr_pump,
        writer,
        reader,
        ready: (url, login_code, login_expires_in, client_id),
        access_supported,
        messaging_supported,
        chat_disabled_acknowledged: _,
        worker_activity,
        worker_dreaming,
        git_tracking,
        repository_events,
        time_observation_supported,
        wait_display_version,
        peer_ports,
        project_continuity,
        openai_context_supported,
        version_notice,
    } = registration;
    let peer_ports = crate::peer_port::PeerPorts::from_env(peer_ports, &client_id)?;
    let (time_observation_supported, wait_display_version) =
        transport.timing_support((time_observation_supported, wait_display_version));
    let github_auth = !metadata.allow.is_empty();
    let login_received_at = std::time::Instant::now();
    if let Some(worker) = options.worker {
        crate::worker::prepare_display(worker);
    }
    let display_session = if options.terminal_frontend() {
        match transport.start_display(
            ui,
            &metadata.cwd,
            metadata.title.as_deref(),
            &url,
            options.worker.is_some(),
        ) {
            Ok(session) => session,
            Err(error) => {
                render::status(
                    "display",
                    "Warning",
                    &format!("Dashboard unavailable: {error}"),
                );
                None
            }
        }
    } else {
        None
    };
    if options.worker.is_some()
        && options.chat.input == chat_io::Input::Terminal
        && display_session.is_none()
    {
        let _ = process.kill().await;
        return Err(Box::new(relay::PermanentFailure(
            "the worker window requires an interactive terminal dashboard".into(),
        )));
    }
    if options.worker.is_none()
        && options.chat.input == chat_io::Input::Terminal
        && options.chat.agent != chat_io::Agent::NextCaller
        && display_session.is_none()
    {
        let _ = process.kill().await;
        return Err(Box::new(relay::PermanentFailure(
            "terminal agent dispatch requires a live dashboard; select another --input mode for headless use".into(),
        )));
    }
    if let Some(notice) = version_notice {
        update::report_connection(notice, options.server.as_deref().unwrap_or(&url));
    }
    if let [owner] = metadata.allow.as_slice() {
        terminal::set_device_owner(owner);
    }
    // Preserve the relay's final authorization outcome even when the transport child exits first.
    let mut incoming = Incoming::start(reader, transport_kind);
    let _link_metrics = display_session
        .as_ref()
        .and_then(|_| link_metrics::observe(metric_channel, &client_id, incoming.closed.clone()));
    if let Some(harness) = &options.harness
        && let Err(error) = harness.check_target(Some(&url))
    {
        let _ = process.kill().await;
        incoming.stop().await;
        return Err(error.into());
    }
    render::status(
        "shell",
        "Progress",
        if options.harness.is_some() {
            "Starting native tools and the explicitly selected harness protocol"
        } else {
            "Starting native tools; optional harnesses stay unloaded"
        },
    );
    let backend = tokio::select! {
        biased;
        error = incoming.disconnected() => { let _ = process.kill().await; return Err(relay::failure(error)); },
        status = process.wait() => {
            let mut error = transport_kind.ended(status);
            if matches!(&transport, Transport::Account { .. }) { error = incoming.after_relay_exit(error).await; }
            return Err(relay::failure(error));
        },
        _ = interrupt.recv() => { let _ = process.kill().await; return Ok(ConnectionExit::Stopped); },
        _ = terminate.recv() => { let _ = process.kill().await; return Ok(ConnectionExit::Stopped); },
        result = timeout(Duration::from_secs(120), Backend::start_with_harness(options.shell_preference()?, options.tty.as_deref(), options.harness.as_ref())) => result.map_err(|_| "local backend startup timed out")??,
    };
    let backend = match Runtime::with_session_control(
        backend.clone(),
        PathBuf::from(&metadata.cwd),
        options.context_roots.clone(),
        management,
    )
    .and_then(|runtime| {
        if let Some(workbench) = &options.workbench {
            runtime.local_shell().bind_workbench(workbench.clone())?;
        }
        runtime.bind_client_id(&client_id)?;
        runtime.configure_timing_version(time_observation_supported, wait_display_version)?;
        runtime.configure_chat(chat_enabled)?;
        if let Some(worker) = options.worker {
            runtime.configure_workers(worker, &options.chat.agent)?;
        }
        runtime.enable_default_skill_sources()?;
        Ok(runtime)
    }) {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = process.start_kill();
            backend.shutdown().await;
            incoming.stop().await;
            let _ = process.wait().await;
            return Err(error.into());
        }
    };
    let _attachment_runtime = match attachment
        .map(|handle| handle.bind_runtime(backend.clone()))
        .transpose()
    {
        Ok(binding) => binding,
        Err(error) => {
            let _ = process.start_kill();
            backend.shutdown().await;
            incoming.stop().await;
            let _ = process.wait().await;
            return Err(error);
        }
    };
    // An explicit --load-harness uses the same lazy registry as a later tool call.
    let discovered = tokio::select! {
        biased;
        error = incoming.disconnected() => Err(error),
        status = process.wait() => {
            let error = transport_kind.ended(status);
            Err(if matches!(&transport, Transport::Account { .. }) { incoming.after_relay_exit(error).await } else { error })
        },
        _ = interrupt.recv() => { let _ = process.start_kill(); backend.shutdown().await; let _ = process.wait().await; return Ok(ConnectionExit::Stopped); },
        _ = terminate.recv() => { let _ = process.start_kill(); backend.shutdown().await; let _ = process.wait().await; return Ok(ConnectionExit::Stopped); },
        result = timeout(Duration::from_secs(180), async {
            if let Some(harness) = &options.harness { harness.activate(&backend).await?; }
            backend.tools().await
        }) => result.map_err(|_| "native tool discovery timed out".to_string()).and_then(|r|r),
    };
    let readiness = discovered.and_then(|_| incoming.ensure_open(&mut process));
    if let Err(mut error) = readiness {
        if matches!(&transport, Transport::Account { .. }) && process.try_wait()?.is_some() {
            error = incoming.after_relay_exit(error).await;
        }
        let _ = process.start_kill();
        backend.shutdown().await;
        incoming.stop().await;
        let _ = process.wait().await;
        return Err(relay::failure(error));
    }
    let login_expires_in = login_expires_in.saturating_sub(login_received_at.elapsed().as_secs());
    let mut output = json!({"url":url,"client_id":client_id,"name":metadata.name,"cwd":metadata.cwd,"hostname":metadata.hostname,"type":"shell"});
    if options.worker.is_some() {
        output["worker"] = json!(crate::worker::display());
    }
    if let Some(harness) = &options.harness {
        output["agent"] = json!(harness.provider.label());
        output["agent_scope"] = json!("protocol_catalog");
    }
    if options.is_local() {
        output["transport"] = json!("local");
        output["auth"] = json!("local_user");
    }
    if let Some(title) = &metadata.title {
        output["title"] = json!(title);
    }
    if github_auth {
        output["auth"] = json!("github");
        output["allow"] = json!(metadata.allow);
    } else {
        output["login_code"] = json!(login_code);
        output["login_expires_in"] = json!(login_expires_in);
    }
    let published: crate::Result<()> = if let Some(runner) = service {
        runner.record("connected", attempt, None, Some(&output), None)
    } else if options.frontend_owned {
        // The owner receives its connection through the private endpoint.
        Ok(())
    } else if chat_enabled && options.chat.input != chat_io::Input::Terminal {
        // External input owns stdout. A local OAuth client still needs its
        // connection URL and one-time code on the operator's stderr.
        if options.is_local() {
            render::local_connection_stderr(&output).map_err(Into::into)
        } else {
            Ok(())
        }
    } else {
        render::connection(&output).map_err(Into::into)
    };
    if let Err(error) = published {
        let _ = process.start_kill();
        backend.shutdown().await;
        incoming.stop().await;
        let _ = process.wait().await;
        return Err(error);
    }
    #[cfg(target_os = "android")]
    magisk::signal_connected();
    if service.is_none() && !options.worker_window_child && !options.frontend_owned {
        let target =
            options
                .username
                .as_ref()
                .zip(options.server.as_ref())
                .map(|(username, server)| account::LastConnection::Relay {
                    username: username.clone(),
                    server: server.clone(),
                });
        #[cfg(target_os = "linux")]
        let target = options
            .local
            .as_ref()
            .map(|settings| account::LastConnection::Local {
                listen: Some(settings.listen.to_string()),
                public_url: settings.public_url.clone(),
                socket: settings.socket_path().map(PathBuf::from),
            })
            .or(target);
        if let Some(target) = target
            && let Err(error) = account::remember_connection(&target)
        {
            render::status(
                "account",
                "Notice",
                &format!("Could not remember connection: {error}"),
            );
        }
    }
    render::status(
        "shell",
        "Connected",
        &format!(
            "CONNECTED  client={}  mode={}  cwd={}  id={}",
            metadata.name, "shell", metadata.cwd, client_id
        ),
    );
    render::status(
        "shell",
        "Result",
        if !chat_enabled {
            "Human chat is disabled. Ctrl-C disconnects this client."
        } else if options.chat.input != chat_io::Input::Terminal {
            "Chat input is enabled. Ctrl-C disconnects this client."
        } else if github_auth {
            "Sign in with an allowed GitHub account. Ctrl-C disconnects this client."
        } else {
            "Enter login_code on the MCP OAuth page. Ctrl-C disconnects and revokes access."
        },
    );
    let local_input = match if options.terminal_frontend() {
        if options.worker.is_some() {
            input::Input::attach_monitor(backend.terminals())
        } else {
            input::Input::attach(backend.terminals())
        }
    } else {
        Ok(None)
    } {
        Ok(input)
            if options.worker.is_none()
                || options.chat.input != chat_io::Input::Terminal
                || input.is_some() =>
        {
            input
        }
        Ok(_) => {
            let _ = process.start_kill();
            backend.shutdown().await;
            incoming.stop().await;
            let _ = process.wait().await;
            return Err(Box::new(relay::PermanentFailure(
                "worker monitor input is unavailable; no hidden terminal fallback is permitted"
                    .into(),
            )));
        }
        Err(error) => {
            let _ = process.start_kill();
            backend.shutdown().await;
            incoming.stop().await;
            let _ = process.wait().await;
            return Err(error.into());
        }
    };
    let git_settings = config::git()?;
    // Git refresh belongs to the connected workspace, including JSONL and
    // background sessions. The display only consumes its optional snapshot.
    let (tracking_sender, mut tracking_events) = tokio::sync::mpsc::channel(8);
    let (event_sender, mut repo_events) = tokio::sync::mpsc::channel(32);
    let git_status = git_status::GitStatus::start(
        PathBuf::from(&metadata.cwd),
        git_settings,
        repository_events.then_some(event_sender),
        git_tracking.then_some(tracking_sender),
    );
    let mut ui_updates = tokio::time::interval(Duration::from_secs(1));
    ui_updates.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let writer = Arc::new(Mutex::new(writer));
    let mut steering_commands = steering::connect_with_chat(&client_id, VERSION, chat_enabled);
    let mut access_commands = access::connect(
        access_supported && admission_server.is_some(),
        admission_server,
        &client_id,
    );
    let mut message_commands = messaging::connect(messaging_supported);
    let mut chat = if !chat_enabled
        || options.frontend_owned
        || (options.chat.input == chat_io::Input::Terminal
            && options.chat.agent == chat_io::Agent::NextCaller)
    {
        None
    } else {
        match chat_io::Session::start(&options.chat, backend.clone()).await {
            Ok(session) => Some(session),
            Err(error) => {
                steering::disconnect();
                access::disconnect();
                messaging::disconnect();
                if let Some(input) = local_input {
                    input.shutdown().await;
                }
                let _ = process.start_kill();
                backend.shutdown().await;
                incoming.stop().await;
                let _ = process.wait().await;
                return Err(Box::new(relay::PermanentFailure(error)));
            }
        }
    };
    let mut steering_updates = tokio::time::interval(Duration::from_secs(1));
    steering_updates.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut requests: JoinSet<io::Result<bool>> = JoinSet::new();
    let mut reload_requested = false;
    let mut intentionally_stopped = false;
    let mut service_updates = tokio::time::interval(Duration::from_secs(1));
    service_updates.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Only registered, connected sessions scan the workspace.
    let cleanup_period = Duration::from_secs(5 * 60);
    let mut cleanup_updates =
        tokio::time::interval_at(tokio::time::Instant::now() + cleanup_period, cleanup_period);
    cleanup_updates.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut managed_cleanup = backend.start_managed_file_cleanup("startup");
    backend.start_workers();
    let mut worker_start_error = if options.worker_window_child {
        worker_window::child_ready(&client_id).err()
    } else {
        None
    };
    #[cfg(all(test, unix))]
    let output_fixture_ready = output_expiry_fixture::runtime_ready(&backend, &client_id, attempt);
    let announcements = async {
        if let Some((username, server)) = options.username.as_deref().zip(options.server.as_deref())
        {
            account::monitor_announcements(server, username).await;
        }
        std::future::pending::<()>().await;
    };
    tokio::pin!(announcements);
    let mut result: crate::Result<()> = 'connected: loop {
        #[cfg(all(test, unix))]
        if let Err(error) = &output_fixture_ready {
            intentionally_stopped = true;
            break Err(error.clone().into());
        }
        if let Some(error) = worker_start_error.take() {
            intentionally_stopped = true;
            break Err(error.into());
        }
        tokio::select! {
            _ = &mut announcements, if display_session.is_some() => {},
            ended = chat_io::input_ended(&mut chat) => match ended {
                Ok(()) if options.chat.input == chat_io::Input::Pipe => {
                    render::status("chat input", "Ready", "Pipe reached EOF; the connected session stays available");
                }
                Ok(()) => { intentionally_stopped = true; break Ok(()); }
                Err(error) => break Err(Box::new(relay::PermanentFailure(error)) as crate::Error),
            },
            _ = steering_updates.tick() => {
                if chat_enabled && let Err(error) = steering::poll() { terminal::notice(&error); }
                access::poll();
                messaging::poll();
            },
            Some(frame) = async {
                tokio::select! {
                    Some(event) = repo_events.recv(), if repository_events => Some(Frame::RepositoryEvent { event }),
                    Some(change) = tracking_events.recv(), if git_tracking => Some(Frame::GitTracking { change }),
                    else => None,
                }
            }, if repository_events || git_tracking => {
                let sent = timeout(Duration::from_secs(10), async {
                    write_frame(&mut *writer.lock().await, &frame).await
                }).await;
                match sent {
                    Ok(Ok(())) => {},
                    Ok(Err(error)) => break Err(error.into()),
                    Err(_) => break Err(transport_kind.result_write_timeout().into()),
                }
            },
            Some(request) = message_commands.recv() => {
                let sent = timeout(Duration::from_secs(10), async {
                    let mut writer = writer.lock().await;
                    if messaging::pending(request.id) {
                        write_frame(&mut *writer, &Frame::Messages { id: request.id, command: request.command }).await?;
                    }
                    Ok::<(), io::Error>(())
                }).await;
                match sent {
                    Ok(Ok(())) => {},
                    Ok(Err(error)) => break Err(error.into()),
                    Err(_) => break Err("native message request write timed out".into()),
                }
            },
            Some(request) = access_commands.recv() => {
                let sent = timeout(Duration::from_secs(10), async {
                    let mut writer = writer.lock().await;
                    if access::pending(request.id) {
                        let frame = match request.command {
                            crate::wire::AccessCommand::Add { principal } if admission_server.is_some() =>
                                Frame::ResolveController { id: request.id, principal },
                            command => Frame::Access { id: request.id, command },
                        };
                        write_frame(&mut *writer, &frame).await?;
                    }
                    Ok::<(), io::Error>(())
                }).await;
                match sent {
                    Ok(Ok(())) => {},
                    Ok(Err(error)) => break Err(error.into()),
                    Err(_) => break Err("session access request write timed out".into()),
                }
            },
            command = steering_commands.recv() => match command {
                Some(steering::Transport::Wire { id, .. }) => {
                    if let Err(error) = send_steering(&writer, id, &backend).await { break Err(error); }
                },
                Some(steering::Transport::Reload) => {
                    while let Some(completed) = requests.try_join_next() {
                        match completed {
                            Ok(Ok(_)) => {},
                            Ok(Err(error)) => break 'connected Err(error.into()),
                            Err(error) => break 'connected Err(error.into()),
                        }
                    }
                    let accepted = if options.temporary {
                        Err("this retired temporary credential cannot restart a session; sign in on the device and reconnect as username@relay-server".into())
                    } else {
                        backend.validate_reload().and_then(|()| restart.accept(&json!({}), requests.len(), &client_id, github_auth)).map(|_| ())
                    };
                    match accepted {
                        Err(error) => { steering::abort_reload(&error); terminal::notice(&error); }
                        Ok(()) => match reclaim_steering(&mut incoming, &writer, &mut steering_commands, &backend, worker_dreaming, worker_activity).await {
                            Ok(()) => { reload_requested = true; break Ok(()); }
                            Err(error) => { steering::abort_reload(&error.to_string()); terminal::notice(&error.to_string()); }
                        },
                    }
                },
                None => {},
            },
            _ = cleanup_updates.tick() => {
                periodic_managed_file_cleanup(&mut managed_cleanup, || {
                    backend.start_managed_file_cleanup("periodic")
                }).await;
            },
            _ = service_updates.tick(), if service.is_some() => {
                if service.expect("guarded service runner").stop_requested() {
                    intentionally_stopped = true;
                    break Ok(());
                }
            },
            _ = ui_updates.tick(), if display_session.is_some() => {
                if terminal::exit_requested()
                    || service.is_some_and(|runner| runner.stop_requested())
                    || (options.worker_window_child && worker_window::child_stop_requested())
                {
                    intentionally_stopped = true;
                    break Ok(());
                }
                if options.worker_window.is_some() {
                    let stopping = tokio::select! {
                        biased;
                        _ = interrupt.recv() => true,
                        _ = terminate.recv() => true,
                        _ = std::future::ready(()) => false,
                    };
                    if stopping {
                        intentionally_stopped = true;
                        break Ok(());
                    }
                }
                if options.worker_window_child
                    && let Err(error) = worker_window::apply_pending_resize(&backend)
                {
                    terminal::notice(&format!("Worker change: {error}"));
                }
                if let Some(controller) = &options.worker_window {
                    controller.lock().await.poll().await;
                }
                if options.worker.is_some() && local_input.as_ref().is_none_or(input::Input::is_finished) {
                    intentionally_stopped = true;
                    break Err(worker_monitor_closed());
                }
                render::set_git_status(git_status.snapshot());
            },
            received = incoming.frames.recv() => {
                let mut local_task_participant = None;
                let (maintenance, frame) = match received {
                    Some(Ok(Some(Frame::LocalTaskCall { id, operation, client_id: original, agent_id, controller, code_context })))
                        if options.is_local() && operation.uses_local_task_participant() && original == client_id
                            && code_context.session_id.is_none() && code_context.thread_id.is_none() => {
                        local_task_participant = Some(agent_id);
                        (false, Some(Ok(Some(Frame::Call { id, operation, controller, attribution: None, code_context: Some(code_context), openai_context: None }))))
                    }
                    Some(Ok(Some(Frame::RelayMaintenance { id, operation }))) if operation.is_relay_maintenance() => (
                        true,
                        Some(Ok(Some(Frame::Call { id, operation, controller: None, attribution: None, code_context: None, openai_context: None }))),
                    ),
                    other => (false, other),
                };
                match frame {
                Some(Ok(Some(Frame::Call {id,operation,controller,attribution,code_context,openai_context}))) => {
                    if let Some(attribution) = &attribution
                        && let Err(error) = attribution.validate() {
                        break Err(error.into());
                    }
                    if let Transport::Account { server } = &transport
                        && !maintenance
                    {
                        let result = attribution.as_ref().ok_or("missing authenticated controller identity").and_then(|source| {
                            match controller_accounts::observe_verified(server, &source.account, &client_id) {
                                Ok(true) => Ok(()),
                                Ok(_) => Err("controller requires local approval; inspect ssmcp controllers on the device"),
                                Err(error) => {
                                    render::status("account", "Warning", &format!("Could not verify local controller policy: {error}"));
                                    Err("local controller policy is unavailable")
                                }
                            }
                        });
                        if let Err(message) = result {
                            write_frame(&mut *writer.lock().await, &Frame::Reply { id, result: Err(message.into()) }).await?;
                            continue;
                        }
                    }
                    while let Some(completed) = requests.try_join_next() {
                        match completed {
                            Ok(Ok(was_tool)) => {
                                if was_tool { git_status.refresh(); }
                            },
                            Ok(Err(error)) => break 'connected Err(error.into()),
                            Err(error) => break 'connected Err(error.into()),
                        }
                    }
                    let (call_scope, openai_observation) = match backend.relay_call_scope(
                        id, attribution.as_deref(), code_context.as_ref(),
                        openai_context.filter(|_| openai_context_supported),
                    ) {
                        Ok(scoped) => scoped,
                        Err(error) => break Err(error.into()),
                    };
                    if let Some(agent_id) = local_task_participant
                        && let Err(error) = call_scope.bind_local_task_participant(agent_id) {
                        break Err(error.into());
                    }
                    let mut code_call = match backend.begin_code_call(&operation, id, controller.as_ref(), attribution.as_deref(), code_context) {
                        Ok(call) => call,
                        Err(error) => break Err(error.into()),
                    };
                    if reload::is_reload(&operation) {
                        #[cfg(target_os = "linux")]
                        if !maintenance && let Some(activity) = &options.activity { activity.record(&operation); }
                        let _controller = render::controller_started(id, controller.as_ref(), attribution.as_deref(), &operation);
                        let crate::wire::Operation::CallTool { arguments, .. } = &operation else { unreachable!() };
                        let mut response = if options.temporary {
                            Err("this retired temporary credential cannot restart a session; sign in on the device and reconnect as username@relay-server".into())
                        } else {
                            backend.validate_reload().and_then(|()| restart.accept(arguments, requests.len(), &client_id, github_auth))
                        };
                        if response.is_ok()
                            && let Err(error) = reclaim_steering(&mut incoming, &writer, &mut steering_commands, &backend, worker_dreaming, worker_activity).await {
                                steering::abort_reload(&error.to_string());
                                response = Err(error.to_string());
                            }
                        let accepted = response.is_ok();
                        if let Some(call) = &mut code_call { call.finish(&response); }
                        let sent = timeout(Duration::from_secs(10), async {
                            let mut writer = writer.lock().await;
                            write_frame(&mut *writer, &Frame::Reply { id, result: response }).await
                        }).await;
                        match sent {
                            Ok(Ok(())) => {},
                            Ok(Err(error)) => break Err(error.into()),
                            Err(_) => break Err(format!("{} reload acknowledgement write timed out", transport_kind.label()).into()),
                        }
                        if accepted {
                            // Flushing the pipe only hands bytes to the local transport process.
                            // Wait for the broker's receipt before terminating
                            // that process, so the ACK cannot be lost in transit.
                            let confirmed = timeout(Duration::from_secs(10), async {
                                loop {
                                    match incoming.frames.recv().await {
                                        Some(Ok(Some(Frame::ReloadCommit { id: acknowledged }))) if acknowledged == id => return Ok::<(), crate::Error>(()),
                                        Some(Ok(Some(Frame::CodeModeFinished { completion }))) => { backend.code_mode_finished(completion)?; }
                                        Some(Ok(Some(Frame::WaitDisplay { snapshot }))) => { backend.wait_display(snapshot)?; }
                                        Some(Ok(Some(Frame::WorkerDreaming { members }))) if worker_dreaming => { apply_worker_dreaming(members)?; }
                                        Some(Ok(Some(Frame::WorkerActivity { members }))) if worker_activity => { apply_worker_activity(members)?; }
                                        Some(Ok(Some(Frame::SteeringReply { id, result }))) => { steering::reply(id, result)?; }
                                        Some(Ok(Some(Frame::MessagesReply { id, result }))) => { messaging::reply(id, result); }
                                        Some(Ok(Some(Frame::AccessReply { id, result }))) => { access::reply(id, result); }
                                        Some(Ok(Some(Frame::Call { id: next_id, .. } | Frame::LocalTaskCall { id: next_id, .. }))) => {
                                            let mut writer = writer.lock().await;
                                            write_frame(&mut *writer, &Frame::Reply { id: next_id, result: Err("client reload is already pending; call list after reconnection".into()) }).await?;
                                        }
                                        Some(Err(error)) => return Err(error.into()),
                                        _ => return Err(format!("{} ended before the server confirmed reload receipt", transport_kind.label()).into()),
                                    }
                                }
                            }).await;
                            match confirmed {
                                Ok(Ok(())) => {},
                                Ok(Err(error)) => break Err(error),
                                Err(_) => {
                                    steering::abort_reload("Server did not confirm reload receipt; client remains running");
                                    render::status("ssmcp", "Error", "Server did not confirm reload receipt; client remains running. Update ssmcpd before using reload.");
                                    continue 'connected;
                                }
                            }
                            render::status("ssmcp", "Progress", "Reload accepted; stopping local jobs and restarting the installed client");
                            reload_requested = true;
                            break Ok(());
                        }
                        continue;
                    }
                    if requests.len() >= MAX_INFLIGHT { break Err("server exceeded the in-flight request limit".into()); }
                    #[cfg(target_os = "linux")]
                    if !maintenance && let Some(activity) = &options.activity { activity.record(&operation); }
                    let backend = backend.clone();
                    let writer = writer.clone();
                    let peers = peer_ports.clone();
                    requests.spawn(async move {
                        let _controller = (!matches!(&operation, crate::wire::Operation::ListTools { .. }))
                            .then(|| render::controller_started(id, controller.as_ref(), attribution.as_deref(), &operation));
                        let was_tool = matches!(&operation, crate::wire::Operation::CallTool { .. });
                        let pending_observation = openai_observation.filter(|observation| {
                            matches!(observation.record(), Ok(false))
                        });
                        let mut result = call_scope.scope(async { match operation {
                            crate::wire::Operation::PeerPort { command } => {
                                if !matches!(*command, crate::wire::peer_port::Command::Close { .. }) { backend.validate_peer_ports()?; }
                                peers.perform(*command).await
                            }
                            op => backend.perform(op).await,
                        }}).await;
                        if let Some(observation) = pending_observation {
                            let _ = observation.record();
                        }
                        if let Some(call) = &mut code_call { call.finish(&result); }
                        // A large native response must not corrupt/disconnect the transport stream.
                        result = call_scope.scope(async {
                            bounded_native_reply(result, |reminder| {
                                terminal::restore_tool_summary_reminder(
                                    &crate::runtime::call_scope::Source::capture(),
                                    reminder,
                                );
                            })
                        }).await;
                        if let Err(error) = &result {
                            call_scope.scope(async {
                                render::scoped_event(
                                    "ssmcp",
                                    &serde_json::json!({"type":"ssmcp.status","level":"Error","message":error}),
                                    crate::runtime::call_scope::Source::capture(),
                                );
                            }).await;
                        }
                        timeout(Duration::from_secs(10),async {
                            let mut writer = writer.lock().await;
                            write_frame(&mut *writer,&Frame::Reply {id,result}).await
                        }).await.map_err(|_| transport_kind.result_write_timeout())??;
                        crate::memory::release_unused_heap();
                        Ok(was_tool)
                    });
                }
                Some(Ok(Some(Frame::CodeModeFinished { completion }))) => {
                    if let Err(error) = backend.code_mode_finished(completion) { break Err(error.into()); }
                }
                Some(Ok(Some(Frame::WorkerActivity { members }))) if worker_activity => {
                    if let Err(error) = apply_worker_activity(members) { break Err(error.into()); }
                }
                Some(Ok(Some(Frame::WorkerDreaming { members }))) if worker_dreaming => {
                    if let Err(error) = apply_worker_dreaming(members) { break Err(error.into()); }
                }
                Some(Ok(Some(Frame::WaitDisplay { snapshot }))) => {
                    if let Err(error) = backend.wait_display(snapshot) { break Err(error.into()); }
                }
                Some(Ok(Some(Frame::SteeringReply { id, result }))) => {
                    if let Err(error) = steering::reply(id, result) { terminal::notice(&error); }
                }
                Some(Ok(Some(Frame::MessagesReply { id, result }))) => messaging::reply(id, result),
                Some(Ok(Some(Frame::ResolvedController { id, principal, provider, subject }))) => {
                    if let Some(server) = admission_server && access::awaiting_proposal(id, &principal) {
                        match access::resolve_grant(id, server, &principal, &provider, &subject) {
                            Ok(()) => {
                                let mut writer = writer.lock().await;
                                if access::awaiting_proposal(id, &principal) {
                                    match timeout(Duration::from_secs(10), write_frame(&mut *writer, &Frame::ApproveResolvedController { id })).await {
                                        Ok(Ok(())) => {},
                                        Ok(Err(error)) => break Err(error.into()),
                                        Err(_) => break Err("controller admission reply timed out".into()),
                                    }
                                }
                            }
                            Err(error) => access::reply(id, Err(error.to_string())),
                        }
                    }
                }
                Some(Ok(Some(Frame::AccessReply { id, result }))) => access::reply(id, result),
                Some(Ok(None)) | None => break Ok(()),
                Some(Ok(Some(Frame::Reject {message}))) => break Err(relay::failure(message)),
                Some(Ok(Some(_))) => break Err(format!("{} received an unexpected protocol frame", transport_kind.label()).into()),
                Some(Err(error)) => break Err(error.into()),
                }
            },
            response = requests.join_next(), if !requests.is_empty() => match response {
                Some(Ok(Ok(was_tool))) => {
                    if was_tool { git_status.refresh(); }
                },
                Some(Ok(Err(error))) => break Err(error.into()),
                Some(Err(error)) => break Err(error.into()),
                None => {},
            },
            _ = interrupt.recv() => { intentionally_stopped = true; break Ok(()); },
            _ = terminate.recv() => { intentionally_stopped = true; break Ok(()); },
        }
    };
    if reload_requested && options.worker_window_child {
        worker_window::child_prepare_reload();
    }
    if worker_activity {
        crate::worker::set_member_activity(Default::default());
    }
    if worker_dreaming {
        crate::worker::set_dreaming_members(Vec::new());
    }
    backend.stop_workers();
    peer_ports.shutdown().await;
    if let Some(chat) = &chat {
        chat.stop();
    }
    if let Some(input) = local_input {
        input.shutdown().await;
    }
    if let Some(chat) = chat.take() {
        chat.shutdown().await;
    }
    backend.disconnect_timing();
    steering::disconnect();
    access::disconnect();
    messaging::disconnect();
    requests.abort_all();
    while requests.join_next().await.is_some() {}
    if terminal::exit_requested() {
        intentionally_stopped = true;
        reload_requested = false;
        result = Ok(());
    }
    if intentionally_stopped && project_continuity && project_identity.is_some() {
        // Receipt delivery is best effort on disconnect. The local stop path
        // independently forgets the predecessor before returning to the caller.
        let _ = timeout(Duration::from_secs(1), async {
            write_frame(&mut *writer.lock().await, &Frame::ProjectForget {}).await
        })
        .await;
    }
    join_managed_file_cleanup(&mut managed_cleanup).await;
    git_status.shutdown().await;
    if matches!(&transport, Transport::Account { .. })
        && !intentionally_stopped
        && !reload_requested
    {
        result = match result {
            Err(error) => Err(incoming.after_connection_error(error).await),
            other => other,
        };
    }
    incoming.stop().await;
    drop(writer);
    let _ = process.start_kill();
    if reload_requested {
        backend.shutdown_for_reload().await;
    } else {
        backend.shutdown().await;
    }
    let _ = process.wait().await;
    drop(display_session);
    render::status("shell", "Result", "DISCONNECTED");
    if reload_requested {
        return Ok(ConnectionExit::Reload { restart });
    }
    result.map(|()| {
        if intentionally_stopped {
            ConnectionExit::Stopped
        } else {
            ConnectionExit::Disconnected
        }
    })
}

/// Print a terminal failure using the selected client log format.
pub fn report_error(error: &str) {
    render::status("ssmcp", "Error", error);
}

/// Report a CLI failure unless its diagnostic was already written as a tool result.
pub fn report_run_error(error: &(dyn std::error::Error + 'static)) {
    if let Some(approval) = error.downcast_ref::<ControllerApprovalRequired>() {
        render::actionable_error("ssmcp", &approval.0);
    } else if !error.is::<computer_control::ReportedOperationError>() {
        report_error(&error.to_string());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn frontend_owner_keeps_chat_and_never_consumes_terminal_input() {
        let mut options = Options::parse_new([OsString::from("alice@relay.example")])
            .unwrap()
            .unwrap();
        assert!(options.terminal_frontend());
        assert!(options.chat_enabled());
        options.frontend_owned = true;
        assert!(!options.terminal_frontend());
        assert!(options.chat_enabled());
    }

    #[tokio::test]
    async fn managed_file_cleanup_does_not_overlap_and_shutdown_waits_for_the_scan() {
        use std::future::Future;

        let (release_first, first) = tokio::sync::oneshot::channel::<()>();
        let mut task = tokio::spawn(async move {
            first.await.unwrap();
        });
        periodic_managed_file_cleanup(&mut task, || {
            panic!("an active cleanup scan must not be replaced")
        })
        .await;

        release_first.send(()).unwrap();
        timeout(Duration::from_secs(2), async {
            while !task.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the released scan completes");

        let (release_second, second) = tokio::sync::oneshot::channel::<()>();
        let mut replacements = 0;
        periodic_managed_file_cleanup(&mut task, || {
            replacements += 1;
            tokio::spawn(async move {
                second.await.unwrap();
            })
        })
        .await;
        assert_eq!(replacements, 1);

        let joining = join_managed_file_cleanup(&mut task);
        tokio::pin!(joining);
        let pending =
            std::future::poll_fn(|cx| std::task::Poll::Ready(joining.as_mut().poll(cx))).await;
        assert!(pending.is_pending(), "shutdown must await the owned scan");
        release_second.send(()).unwrap();
        timeout(Duration::from_secs(2), joining)
            .await
            .expect("shutdown joins the released scan");
    }

    #[test]
    fn worker_capacity_changes_accumulate_with_checked_bounds() {
        let total = worker_total_after_delta(0, 3).unwrap();
        let total = worker_total_after_delta(total, 2).unwrap();
        assert_eq!(total, 5);
        assert_eq!(worker_total_after_delta(total, -5).unwrap(), 0);
        assert!(worker_total_after_delta(0, -1).is_err());
        assert!(worker_total_after_delta(128, 1).is_err());
        assert!(worker_total_after_delta(1, i32::MAX).is_err());
        assert!(worker_total_after_delta(1, i32::MIN).is_err());
    }

    #[test]
    fn worker_resize_arguments_preserve_literals_and_harness_tail() {
        let original = [
            "--title",
            "--worker",
            "--worker=3",
            "--worker-k",
            "2",
            "--load-harness",
            "fixture",
            "--",
            "--worker",
            "99",
        ]
        .map(OsString::from);
        let rewritten = worker_arguments(&original, 7, true, false).unwrap();
        let expected = [
            "--title",
            "--worker",
            "--worker=7",
            "--worker-k",
            "2",
            "--load-harness",
            "fixture",
            WORKER_WINDOW_CHILD_FLAG,
            "--",
            "--worker",
            "99",
        ]
        .map(OsString::from);
        assert_eq!(rewritten, expected);
    }

    #[test]
    fn worker_resize_zero_discards_only_worker_startup_settings() {
        let original = [
            "--title",
            "--worker",
            "--worker",
            "3",
            "--worker-k=2",
            "--agent",
            "codex",
            "--agent-argv-file",
            "--worker=99",
        ]
        .map(OsString::from);
        let rewritten = worker_arguments(&original, 0, false, true).unwrap();
        assert_eq!(rewritten, ["--title", "--worker"].map(OsString::from));
        assert!(worker_arguments(&original, 0, true, false).is_err());
        assert!(worker_arguments(&original, 129, true, false).is_err());
    }

    #[test]
    fn dynamic_worker_creation_uses_external_agents_by_default() {
        let original = [
            "--server",
            "https://relay.test",
            "--agent",
            "codex",
            "--agent-argv-file",
            "literal",
            "--title",
            "worker pool",
        ]
        .map(OsString::from);
        let rewritten = worker_arguments(&original, 2, true, true).unwrap();
        assert_eq!(
            rewritten,
            [
                "--server",
                "https://relay.test",
                "--title",
                "worker pool",
                "--worker",
                "2",
                WORKER_WINDOW_CHILD_FLAG,
            ]
            .map(OsString::from)
        );
    }

    #[test]
    fn worker_window_split_preserves_argv_and_normal_chat() {
        let args = [
            "--server",
            "https://relay.example",
            "--name",
            "worker fixture",
            "--worker=3",
            "--title",
            "spaces; $(literal) 中文",
            "--no-watchdog",
        ]
        .map(OsString::from)
        .to_vec();
        let mut parent = Options::parse(args.clone()).unwrap().unwrap();
        let child_args = parent.worker_window_arguments(&args).unwrap();
        assert_eq!(&child_args[..args.len()], args.as_slice());
        assert_eq!(child_args.last().unwrap(), WORKER_WINDOW_CHILD_FLAG);
        let child = Options::parse(child_args.clone()).unwrap().unwrap();
        assert!(child.worker_window_child);
        assert_eq!(child.worker.unwrap().count, 3);
        assert_eq!(child.chat.agent, chat_io::Agent::Remote);
        assert_eq!(child.chat.input, chat_io::Input::Terminal);
        assert!(child.worker_window_arguments(&child_args).is_none());
        parent.become_worker_controller();
        assert!(parent.worker.is_none());
        assert_eq!(parent.chat, chat_io::Settings::default());
        assert!(parent.chat.arguments().is_empty());
        assert_eq!(parent.server, child.server);
        assert_eq!(parent.name, child.name);
        assert_eq!(parent.title, child.title);
        assert_eq!(parent.watchdog, child.watchdog);
        assert!(parent.worker_window_arguments(&args).is_none());
    }

    #[test]
    fn worker_window_keeps_background_and_headless_pools_single() {
        for flags in [
            vec!["--worker", "3", "--daemon"],
            vec!["--worker", "3", "--input", "none"],
        ] {
            let args = ["--server", "https://relay.example", "--name", "single-pool"]
                .into_iter()
                .chain(flags)
                .map(OsString::from)
                .collect::<Vec<_>>();
            let options = Options::parse(args.clone()).unwrap().unwrap();
            assert!(options.worker_window_arguments(&args).is_none());
            assert_eq!(options.worker.unwrap().count, 3);
            assert_eq!(options.chat.agent, chat_io::Agent::Remote);
            let saved = options.session_spec().unwrap();
            let restored = Options::parse_saved(&saved).unwrap().unwrap();
            let saved_args = saved.args.iter().map(OsString::from).collect::<Vec<_>>();
            assert!(restored.worker_window_arguments(&saved_args).is_none());
            assert_eq!(restored.chat.input, chat_io::Input::None);
        }
    }

    #[test]
    fn worker_window_marker_requires_one_foreground_pool() {
        for flags in [
            vec![WORKER_WINDOW_CHILD_FLAG],
            vec![
                "--worker",
                "3",
                WORKER_WINDOW_CHILD_FLAG,
                WORKER_WINDOW_CHILD_FLAG,
            ],
            vec!["--worker", "3", "--daemon", WORKER_WINDOW_CHILD_FLAG],
            vec!["--worker", "3", "--input", "none", WORKER_WINDOW_CHILD_FLAG],
        ] {
            let args = ["--server", "https://relay.example"]
                .into_iter()
                .chain(flags)
                .map(OsString::from);
            assert!(Options::parse(args).is_err());
        }
        let title = Options::parse(
            [
                "--server",
                "https://relay.example",
                "--worker",
                "3",
                "--title",
                WORKER_WINDOW_CHILD_FLAG,
            ]
            .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        assert!(!title.worker_window_child);
        let child = Options::parse(
            [
                "--server",
                "https://relay.example",
                "--name",
                "child-fixture",
                "--worker",
                "3",
                WORKER_WINDOW_CHILD_FLAG,
            ]
            .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        let mut saved = child.session_spec().unwrap();
        saved.args.push(WORKER_WINDOW_CHILD_FLAG.into());
        assert!(Options::parse_saved(&saved).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn worker_window_explicit_executor_remains_only_in_child() {
        let executable = std::env::current_exe().unwrap();
        let mut args = [
            "--server",
            "https://relay.example",
            "--worker",
            "2",
            "--worker-k",
            "0.5",
            "--agent",
            "exec",
            "--agent-exec",
        ]
        .map(OsString::from)
        .to_vec();
        args.push(executable.as_os_str().to_owned());
        let mut parent = Options::parse(args.clone()).unwrap().unwrap();
        let child_args = parent.worker_window_arguments(&args).unwrap();
        let child = Options::parse(child_args).unwrap().unwrap();
        assert_eq!(child.worker.unwrap().factor, 0.5);
        assert_eq!(
            child.chat.agent,
            chat_io::Agent::Exec {
                program: executable,
                argv_file: None
            }
        );
        parent.become_worker_controller();
        assert!(parent.worker.is_none());
        assert_eq!(parent.chat.agent, chat_io::Agent::NextCaller);
        assert!(parent.chat.arguments().is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn worker_flags_default_remote_and_save_explicit_headless_execution() {
        let parse = |args: &[&str]| {
            Options::parse(
                ["--server", "https://relay.example"]
                    .into_iter()
                    .chain(args.iter().copied())
                    .map(OsString::from),
            )
            .unwrap()
            .unwrap()
        };
        let default = parse(&["--worker", "10"]);
        assert_eq!(
            default.worker,
            Some(crate::worker::Config {
                count: 10,
                factor: 1.0
            })
        );
        assert_eq!(default.chat.agent, chat_io::Agent::Remote);
        assert_eq!(default.chat.input, chat_io::Input::Terminal);
        assert!(default.harness.is_none());
        let explicit = parse(&[
            "--name",
            "worker-fixture",
            "--worker",
            "3",
            "--worker-k",
            "0.5",
            "--input",
            "none",
            "--agent",
            "codex",
        ]);
        let saved = explicit.session_spec().unwrap();
        let restored = Options::parse_saved(&saved).unwrap().unwrap();
        assert_eq!(restored.worker, explicit.worker);
        assert_eq!(restored.chat.agent, chat_io::Agent::Codex);
        assert_eq!(restored.chat.input, chat_io::Input::None);
        assert!(!saved_chat_enabled(&saved));
    }

    #[test]
    fn remote_worker_defaults_and_saved_pools_need_no_advanced_chat_flags() {
        let parse = |args: &[&str]| {
            Options::parse(
                ["--server", "https://relay.example"]
                    .into_iter()
                    .chain(args.iter().copied())
                    .map(OsString::from),
            )
            .unwrap()
            .unwrap()
        };
        let normal = parse(&[]);
        assert_eq!(normal.chat.agent, chat_io::Agent::NextCaller);
        assert_eq!(normal.chat.input, chat_io::Input::Terminal);
        assert!(normal.worker.is_none());
        for args in [
            vec!["--name", "remote-fixture", "--worker", "2"],
            vec![
                "--name",
                "remote-fixture",
                "--worker",
                "2",
                "--agent",
                "remote",
            ],
            vec![
                "--name",
                "remote-fixture",
                "--worker",
                "2",
                "--agent",
                "next-caller",
            ],
        ] {
            let options = parse(&args);
            assert_eq!(options.chat.agent, chat_io::Agent::Remote);
            assert_eq!(options.chat.input, chat_io::Input::Terminal);
            assert_eq!(options.worker.unwrap().count, 2);
            assert!(options.harness.is_none());
            let saved = options.session_spec().unwrap();
            validate_session_spec(&saved).unwrap();
            let restored = Options::parse_saved(&saved).unwrap().unwrap();
            assert_eq!(restored.chat.agent, chat_io::Agent::Remote);
            assert_eq!(restored.chat.input, chat_io::Input::None);
            assert_eq!(restored.worker, options.worker);
            assert!(!saved_chat_enabled(&saved));
        }
        let background = parse(&["--worker", "2", "--daemon"]);
        assert_eq!(background.chat.agent, chat_io::Agent::Remote);
        assert_eq!(background.chat.input, chat_io::Input::None);
        #[cfg(not(target_os = "linux"))]
        assert!(
            Options::parse(
                [
                    "--server",
                    "https://relay.example",
                    "--worker",
                    "2",
                    "--agent",
                    "codex"
                ]
                .map(OsString::from)
            )
            .is_err()
        );
        for flag in ["--help", "-h", "--help-full"] {
            assert!(
                Options::parse(["--worker", "2", "--agent", flag].map(OsString::from))
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn worker_flags_reject_ambiguous_counts_factors_and_hidden_chat_inputs() {
        for args in [
            vec!["--worker", "0"],
            vec!["--worker", "129"],
            vec!["--worker-k", "1"],
            vec!["--worker", "2", "--worker-k", "NaN"],
            vec!["--worker", "2", "--worker", "3"],
            vec!["--worker", "2", "--input", "pipe"],
            vec!["--worker", "2", "--load-harness", "codex"],
            vec!["--worker", "2", "--list-tools"],
        ] {
            assert!(
                Options::parse(
                    ["--server", "https://relay.example"]
                        .into_iter()
                        .chain(args)
                        .map(OsString::from)
                )
                .is_err()
            );
        }
    }

    #[test]
    fn tool_alias_dispatch_preserves_arguments_and_only_matches_the_command() {
        for command in ["tool", "tools"] {
            for tail in [
                vec![],
                vec!["status"],
                vec!["check"],
                vec!["update"],
                vec!["--help"],
                vec!["unsupported"],
            ] {
                let args = std::iter::once(command)
                    .chain(tail.iter().copied())
                    .map(OsString::from)
                    .collect::<Vec<_>>();
                assert_eq!(tool_repository_arguments(&args), Some(&args[1..]));
            }
        }
        for args in [
            vec![],
            vec!["--name", "tool"],
            vec!["resume", "tool"],
            vec!["toolish"],
        ] {
            let args = args.into_iter().map(OsString::from).collect::<Vec<_>>();
            assert!(tool_repository_arguments(&args).is_none());
        }
    }

    #[test]
    fn unknown_new_commands_do_not_report_a_removed_ssh_connection() {
        for args in [
            vec!["unknown-command"],
            vec!["relay.example"],
            vec!["--server", "https://relay.example", "unknown-command"],
        ] {
            let error = Options::parse_new(args.into_iter().map(OsString::from))
                .err()
                .unwrap();
            assert_eq!(
                error,
                "unrecognized command or destination; see ssmcp --help. For tool sources use ssmcp tools [status|check|update]; for a connection use ssmcp username@server"
            );
            assert!(!error.contains("SSH"));
        }
    }

    #[test]
    fn connection_diagnostics_preserve_relay_targets_and_explicit_legacy_ssh() {
        let named = Options::parse_new(["alice@relay.example"].map(OsString::from))
            .unwrap()
            .unwrap();
        assert_eq!(named.username.as_deref(), Some("alice"));
        assert_eq!(named.server.as_deref(), Some("https://relay.example"));
        assert!(named.destination.is_none());
        for args in [
            vec![],
            vec!["--server", "https://relay.example"],
            vec!["--worker", "3"],
            vec!["--username", "alice"],
        ] {
            assert!(Options::parse_new(args.into_iter().map(OsString::from)).is_err());
        }
        let legacy = Options::parse_new(["--ssh", "alice@relay.example"].map(OsString::from))
            .unwrap()
            .unwrap();
        assert_eq!(legacy.destination.as_deref(), Some("alice@relay.example"));
        assert!(legacy.server.is_none());
        assert!(legacy.username.is_none());
    }

    #[test]
    fn retired_resume_command_is_rejected_before_startup() {
        let expected = "conversation resume is no longer available; start ssmcp for a live session";
        for flags in [
            vec![],
            vec!["--server", "https://relay.example"],
            vec!["--worker", "3"],
            vec!["--daemon"],
            vec!["--input", "none"],
            vec!["--help"],
        ] {
            let args = ["resume"].into_iter().chain(flags).map(OsString::from);
            assert_eq!(Options::parse_new(args).err().unwrap(), expected);
        }
        assert!(!HELP.contains("ssmcp resume"));
        assert!(!HELP_FULL.contains("ssmcp resume"));
    }

    #[test]
    fn resume_remains_literal_in_titles() {
        let title =
            Options::parse_new(["alice@relay.example", "--title", "resume"].map(OsString::from))
                .unwrap()
                .unwrap();
        assert_eq!(title.title.as_deref(), Some("resume"));
    }

    #[tokio::test]
    async fn admission_eof_retries_but_explicit_rejection_and_incompatible_frames_stop() {
        let principal = "fixture@relay.example".to_string();
        let allow = [principal.clone()];
        for (frame, retry) in [
            (None, true),
            (
                Some(Frame::Reject {
                    message: "denied".into(),
                }),
                false,
            ),
            (Some(Frame::ResolveController { id: 0, principal }), false),
        ] {
            let mut bytes = Vec::new();
            if let Some(frame) = frame {
                write_frame(&mut bytes, &frame).await.unwrap();
            }
            let error = admit_controller(
                &mut bytes.as_slice(),
                &mut tokio::io::sink(),
                "https://relay.example",
                &allow,
            )
            .await
            .unwrap_err();
            assert_eq!(watchdog_retries(true, Some(error.as_ref())), retry);
        }
    }

    #[test]
    fn watchdog_keeps_retrying_transient_transport_errors() {
        let closed_monitor = worker_monitor_closed();
        assert!(!watchdog_retries(true, Some(closed_monitor.as_ref())));
        let disconnected = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
        assert!(watchdog_retries(true, Some(&disconnected)));
        assert!(!watchdog_retries(false, Some(&disconnected)));
        assert!(watchdog_retries(true, None));
        assert!(!watchdog_retries(true, Some(&UnsupportedWireProtocol)));
        assert!(!watchdog_retries(
            true,
            Some(&ControllerApprovalRequired("approval required".into()))
        ));
        assert!(!watchdog_retries(
            true,
            Some(&relay::PermanentFailure("rejected".into()))
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_socket_option_accepts_default_and_custom_paths_without_eating_flags() {
        let default =
            Options::parse(["local", "--socket", "--name", "socket-fixture"].map(OsString::from))
                .unwrap()
                .unwrap();
        assert!(default.is_local());
        assert_eq!(default.name.as_deref(), Some("socket-fixture"));
        assert_eq!(
            default
                .local
                .as_ref()
                .unwrap()
                .socket_path()
                .unwrap()
                .file_name()
                .unwrap(),
            "mcp.sock"
        );
        for args in [
            vec!["local", "--socket", "/tmp/private/mcp.sock"],
            vec!["local", "--socket=/tmp/private/mcp.sock"],
        ] {
            let parsed = Options::parse(args.into_iter().map(OsString::from))
                .unwrap()
                .unwrap();
            assert_eq!(
                parsed.local.as_ref().unwrap().socket_path(),
                Some(std::path::Path::new("/tmp/private/mcp.sock"))
            );
        }
        let title = Options::parse(["local", "--title", "--socket"].map(OsString::from))
            .unwrap()
            .unwrap();
        assert_eq!(title.title.as_deref(), Some("--socket"));
        assert!(title.local.as_ref().unwrap().socket_path().is_none());
        for args in [
            vec!["local", "--socket=relative.sock"],
            vec!["local", "--socket="],
            vec!["local", "--socket", "--socket"],
            vec![
                "--server",
                "https://remote.example",
                "--socket",
                "/tmp/private/mcp.sock",
            ],
        ] {
            assert!(Options::parse(args.into_iter().map(OsString::from)).is_err());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn mcp_host_and_installer_share_the_endpoint_across_reload() {
        for (args, expected) in [
            (vec!["mcp"], local::install::default_listener()),
            (
                vec!["mcp", "--listen", "[::1]:9876"],
                "[::1]:9876".parse().unwrap(),
            ),
        ] {
            let args = args.into_iter().map(OsString::from).collect::<Vec<_>>();
            let options = Options::parse(args.clone()).unwrap().unwrap();
            assert_eq!(options.local.as_ref().unwrap().listen, expected);
            let restart = reload::connection_arguments(args, &options, false).unwrap();
            assert_eq!(
                Options::parse(restart)
                    .unwrap()
                    .unwrap()
                    .local
                    .unwrap()
                    .listen,
                expected
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_options_do_not_select_or_persist_a_remote_account() {
        let options = Options::parse_with_default(
            ["local", "--listen", "127.0.0.1:0", "--title", "--server"].map(OsString::from),
            Some("saved@remote.example"),
        )
        .unwrap()
        .unwrap();
        assert!(options.is_local());
        assert!(options.destination.is_none());
        assert!(options.server.is_none());
        assert_eq!(options.title.as_deref(), Some("--server"));
        assert!(options.session_spec().is_err());
        assert!(
            Options::parse(
                ["local", "--public-url", "https://workstation.local"].map(OsString::from)
            )
            .is_err()
        );
        for flags in [
            [
                "local",
                "--public-url",
                "https://workstation.local",
                "--listen",
                "127.0.0.1:8765",
            ],
            [
                "local",
                "--listen",
                "127.0.0.1:8765",
                "--public-url",
                "https://workstation.local",
            ],
        ] {
            assert!(
                Options::parse(flags.map(OsString::from))
                    .unwrap()
                    .unwrap()
                    .is_local()
            );
        }
        for flags in [
            vec!["local", "--server", "https://remote.example"],
            vec!["local", "--username", "alice"],
            vec!["local", "--allow", "alice@github"],
            vec!["local", "--daemon"],
            vec!["local", "--session-control"],
            vec!["local", "--list-tools"],
            vec!["local", "alice@remote.example"],
        ] {
            assert!(Options::parse(flags.into_iter().map(OsString::from)).is_err());
        }
    }

    use super::*;

    #[test]
    fn setup_defaults_the_host_after_parsing_options_without_swallowing_explicit_hosts() {
        let options = Options::parse_with_default(
            ["--name", "dev machine", "--daemon"].map(OsString::from),
            Some("ssmcp.lmm.best"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(options.destination.as_deref(), Some("ssmcp.lmm.best"));
        assert_eq!(options.name.as_deref(), Some("dev machine"));
        assert!(options.daemon);
        let explicit = Options::parse_with_default(
            ["--name", "dev", "user@example.test"].map(OsString::from),
            Some("ssmcp.lmm.best"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(explicit.destination.as_deref(), Some("user@example.test"));
        let account = Options::parse(["--name", "dev"].map(OsString::from))
            .unwrap()
            .unwrap();
        assert!(account.destination.is_none() && account.server.is_none());
        assert_eq!(account.name.as_deref(), Some("dev"));
    }

    #[test]
    fn session_children_inherit_access_without_management_authority() {
        let parent = Options::parse(
            [
                "--name",
                "manager",
                "--session-control",
                "--watchdog",
                "--reconnect-delay",
                "20",
                "--username",
                "octocat",
                "--server",
                "https://relay.example",
            ]
            .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        let template = parent.session_spec().unwrap();
        assert!(template.args.iter().any(|arg| arg == "--session-control"));
        let child = child_session_spec(
            &template,
            "worker".into(),
            std::env::current_dir().unwrap(),
            Some("--help".into()),
            Some(true),
            Some(2),
        )
        .unwrap();
        let parsed = Options::parse(child.args.iter().map(OsString::from))
            .unwrap()
            .unwrap();
        assert_eq!(parsed.username, parent.username);
        assert!(parsed.allow.is_empty());
        assert_eq!(parsed.destination, parent.destination);
        assert_eq!(parsed.server, parent.server);
        assert_eq!(parsed.title.as_deref(), Some("--help"));
        assert_eq!(parsed.name.as_deref(), Some("worker"));
        assert!(!parsed.session_control);
        assert!(!parsed.daemon);
        assert_eq!(parsed.reconnect_delay_secs, 2);
        validate_session_spec(&child).unwrap();
        let without_watchdog = child_session_spec(
            &template,
            "manual".into(),
            std::env::current_dir().unwrap(),
            None,
            Some(false),
            None,
        )
        .unwrap();
        assert!(!without_watchdog.watchdog);
        assert_eq!(without_watchdog.reconnect_delay_secs, 5);
        assert!(
            child_session_spec(
                &template,
                "worker".into(),
                std::env::current_dir().unwrap(),
                None,
                Some(false),
                Some(2),
            )
            .is_err()
        );
    }

    #[test]
    fn service_runner_rejects_recursive_and_mismatched_manifests() {
        let parent = Options::parse(["--name", "worker", "work-server"].map(OsString::from))
            .unwrap()
            .unwrap();
        let mut spec = parent.session_spec().unwrap();
        validate_session_spec(&spec).unwrap();
        spec.args.insert(0, "--daemon".into());
        assert!(validate_session_spec(&spec).is_err());
        spec.args.remove(0);
        spec.name = "different".into();
        assert!(validate_session_spec(&spec).is_err());
    }

    #[test]
    fn background_and_watchdog_options_have_bounded_explicit_lifecycles() {
        let normal = Options::parse(["host"].map(OsString::from))
            .unwrap()
            .unwrap();
        assert!(!normal.daemon && normal.watchdog);
        let retry = Options::parse(["--watchdog", "host"].map(OsString::from))
            .unwrap()
            .unwrap();
        assert_eq!(retry.reconnect_delay_secs, 5);
        for delay in ["1", "3600"] {
            let options = Options::parse(
                ["--daemon", "--watchdog", "--reconnect-delay", delay, "host"].map(OsString::from),
            )
            .unwrap()
            .unwrap();
            assert!(options.daemon && options.watchdog);
            assert_eq!(options.reconnect_delay_secs.to_string(), delay);
        }
        for delay in ["0", "3601", "-1", "five"] {
            assert!(
                Options::parse(
                    ["--watchdog", "--reconnect-delay", delay, "host"].map(OsString::from)
                )
                .is_err()
            );
        }
        let custom = Options::parse(["--reconnect-delay", "5", "host"].map(OsString::from))
            .unwrap()
            .unwrap();
        assert!(custom.watchdog);
        for args in [
            vec!["--no-watchdog", "--reconnect-delay", "5", "host"],
            vec!["--watchdog", "--no-watchdog", "host"],
            vec!["--no-watchdog", "--watchdog", "host"],
        ] {
            assert!(Options::parse(args.into_iter().map(OsString::from)).is_err());
        }
        let disabled = Options::parse(["--no-watchdog", "host"].map(OsString::from))
            .unwrap()
            .unwrap();
        assert!(!disabled.watchdog);
        let saved = disabled.session_spec().unwrap();
        assert!(saved.args.iter().any(|arg| arg == "--no-watchdog"));
        validate_session_spec(&saved).unwrap();
        assert!(
            !Options::parse(saved.args.iter().map(OsString::from))
                .unwrap()
                .unwrap()
                .watchdog
        );
        for args in [vec!["--list-tools"], vec!["--list-tools", "--no-watchdog"]] {
            let discovery = Options::parse(args.into_iter().map(OsString::from))
                .unwrap()
                .unwrap();
            assert!(discovery.list_tools && !discovery.watchdog);
        }
        for flag in ["--daemon", "--watchdog"] {
            assert!(Options::parse([flag, "--list-tools"].map(OsString::from)).is_err());
        }
    }

    #[test]
    fn account_connections_preserve_origin_and_never_store_credentials_in_session_args() {
        let options = Options::parse(
            [
                "--server",
                "https://example.com",
                "--name",
                "account-device",
            ]
            .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        assert!(options.destination.is_none());
        assert_eq!(options.server.as_deref(), Some("https://example.com"));
        let spec = options.session_spec().unwrap();
        validate_session_spec(&spec).unwrap();
        assert!(
            spec.args
                .windows(2)
                .any(|pair| pair == ["--server", "https://example.com"])
        );
        assert!(
            !spec
                .args
                .iter()
                .any(|arg| arg.contains("token") || arg.contains("credential"))
        );
        for args in [
            vec!["--server", "https://example.com", "ssh-host"],
            vec!["--server", "https://example.com", "-i", "key"],
            vec!["--server", "https://example.com", "-p", "22"],
            vec!["--server", "https://example.com", "--list-tools"],
            vec!["--server", "http://example.com"],
        ] {
            assert!(Options::parse(args.into_iter().map(OsString::from)).is_err());
        }
    }

    #[test]
    fn legacy_ssh_identity_and_new_long_identity_option_remain_equivalent() {
        for flag in ["-i", "--identity"] {
            let options = Options::parse([flag, "/tmp/key", "ssh-host"].map(OsString::from))
                .unwrap()
                .unwrap();
            assert_eq!(
                options.identity.as_deref(),
                Some(std::ffi::OsStr::new("/tmp/key"))
            );
            assert!(options.server.is_none());
        }
    }

    #[test]
    fn retired_join_is_not_a_reusable_connection_destination() {
        assert!(Options::parse(["join", "--token", "retired"].map(OsString::from)).is_err());
    }

    #[test]
    fn disabled_chat_is_saved_as_a_literal_and_inherited_by_local_children() {
        let options = Options::parse(
            [
                "--name",
                "quiet",
                "--server",
                "https://relay.example",
                "--title",
                "--input",
                "--input",
                "none",
            ]
            .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        let spec = options.session_spec().unwrap();
        validate_session_spec(&spec).unwrap();
        assert!(!saved_chat_enabled(&spec));
        let restored = Options::parse_saved(&spec).unwrap().unwrap();
        assert_eq!(restored.chat.input, chat_io::Input::None);
        assert_eq!(restored.chat.agent, chat_io::Agent::NextCaller);
        assert_eq!(restored.title.as_deref(), Some("--input"));
        let child = child_session_spec(
            &spec,
            "quiet-child".into(),
            spec.cwd.clone(),
            None,
            None,
            None,
        )
        .unwrap();
        assert!(!saved_chat_enabled(&child));
        assert_eq!(
            Options::parse_saved(&child).unwrap().unwrap().chat.input,
            chat_io::Input::None
        );
        assert!(
            Options::parse(
                [
                    "--server",
                    "https://relay.example",
                    "--input",
                    "none",
                    "--agent",
                    "codex",
                ]
                .map(OsString::from)
            )
            .is_err()
        );
    }

    #[test]
    fn legacy_saved_sessions_preserve_disabled_watchdog() {
        let options =
            Options::parse(["--name", "legacy", "--no-watchdog", "host"].map(OsString::from))
                .unwrap()
                .unwrap();
        let mut legacy = options.session_spec().unwrap();
        legacy.args.retain(|arg| arg != "--no-watchdog");
        validate_session_spec(&legacy).unwrap();
        assert!(!Options::parse_saved(&legacy).unwrap().unwrap().watchdog);
        let child = child_session_spec(
            &legacy,
            "child".into(),
            std::env::current_dir().unwrap(),
            None,
            None,
            None,
        )
        .unwrap();
        assert!(!child.watchdog);
        assert!(child.args.iter().any(|arg| arg == "--no-watchdog"));
        legacy.args.insert(0, "--watchdog".into());
        assert!(validate_session_spec(&legacy).is_err());
    }

    #[test]
    fn background_manifest_retains_native_connection_arguments_without_recursing() {
        for (args, expected_allow) in [
            (
                vec![
                    "--daemon",
                    "--watchdog",
                    "--reconnect-delay",
                    "7",
                    "--name",
                    "workstation",
                    "--title",
                    "--daemon",
                    "--server",
                    "https://relay.example",
                    "--username",
                    "octocat",
                    "--theme",
                    "nord",
                ],
                Vec::<&str>::new(),
            ),
            (
                vec![
                    "--daemon",
                    "--watchdog",
                    "--reconnect-delay",
                    "7",
                    "--name",
                    "workstation",
                    "--title",
                    "--daemon",
                    "-i",
                    "key with spaces",
                    "-F",
                    "config with spaces",
                    "-p",
                    "2222",
                    "--theme",
                    "nord",
                    "user@host",
                ],
                vec![],
            ),
        ] {
            let options = Options::parse(args.into_iter().map(OsString::from))
                .unwrap()
                .unwrap();
            let spec = options.session_spec().unwrap();
            assert_eq!(spec.name, "workstation");
            assert!(spec.cwd.is_absolute());
            assert!(spec.watchdog);
            assert_eq!(spec.reconnect_delay_secs, 7);
            assert_eq!(session_title(&spec).unwrap().as_deref(), Some("--daemon"));
            let restored = Options::parse(spec.args.into_iter().map(OsString::from))
                .unwrap()
                .unwrap();
            assert!(!restored.daemon);
            assert_eq!(restored.title.as_deref(), Some("--daemon"));
            assert_eq!(restored.allow, expected_allow);
            assert_eq!(
                restored.identity,
                options
                    .identity
                    .as_ref()
                    .map(|path| spec.cwd.join(path).into_os_string())
            );
            assert_eq!(
                restored.config,
                options
                    .config
                    .as_ref()
                    .map(|path| spec.cwd.join(path).into_os_string())
            );
            assert_eq!(restored.port, options.port);
            assert_eq!(restored.destination, options.destination);
            assert_eq!(restored.server, options.server);
            assert_eq!(restored.shell, options.shell);
            assert!(restored.theme.is_none());
        }
    }

    #[test]
    fn daemon_resource_limits_round_trip_in_saved_arguments() {
        let options = Options::parse(
            [
                "--daemon",
                "--name",
                "limited",
                "--input",
                "none",
                "--cpu-limit",
                "0250%",
                "--memory-limit=2GiB",
                "--server",
                "https://relay.example",
            ]
            .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        let spec = options.session_spec().unwrap();
        assert_eq!(
            saved_resource_limits(&spec).unwrap(),
            options.resource_limits
        );
        assert_eq!(
            saved_resource_limits(&spec).unwrap().arguments(),
            ["--cpu-limit", "250%", "--memory-limit", "2147483648"]
        );
        let restored = Options::parse_saved(&spec).unwrap().unwrap();
        assert_eq!(restored.resource_limits, options.resource_limits);
        assert!(!restored.daemon);
        assert_eq!(
            validate_session_spec(&spec).is_ok(),
            cfg!(target_os = "linux")
        );
        assert!(
            serde_json::to_value(&spec)
                .unwrap()
                .get("resource_limits")
                .is_none()
        );
    }

    #[test]
    fn saved_resource_limit_scan_respects_values_and_argument_boundary() {
        let mut spec = Options::parse(
            ["--name", "limited", "--server", "https://relay.example"].map(OsString::from),
        )
        .unwrap()
        .unwrap()
        .session_spec()
        .unwrap();
        spec.args = [
            "--title",
            "--cpu-limit=900%",
            "--name",
            "--memory-limit",
            "--context-root",
            "/unused/metadata-only",
            "--cpu-limit",
            "50%",
            "--memory-limit=64M",
            "--",
            "--cpu-limit=1000%",
        ]
        .map(str::to_owned)
        .into();
        assert_eq!(
            saved_resource_limits(&spec).unwrap().arguments(),
            ["--cpu-limit", "50%", "--memory-limit", "67108864"]
        );
        spec.args = ["--cpu-limit"].map(str::to_owned).into();
        assert!(saved_resource_limits(&spec).is_err());
        for args in [
            vec!["--cpu-limit"],
            vec!["--memory-limit"],
            vec!["--cpu-limit=50", "--cpu-limit", "60"],
            vec!["--memory-limit", "1G", "--memory-limit=2G"],
            vec!["--list-tools", "--cpu-limit=50"],
        ] {
            assert!(Options::parse(args.into_iter().map(OsString::from)).is_err());
        }
    }

    #[test]
    fn log_format_options_only_select_display_and_are_not_forwarded() {
        let pretty = Options::parse(["host"].map(OsString::from))
            .unwrap()
            .unwrap();
        let jsonl = Options::parse(["--log-format", "jsonl", "host"].map(OsString::from))
            .unwrap()
            .unwrap();
        let verbose = Options::parse(["--verbose", "--no-color", "host"].map(OsString::from))
            .unwrap()
            .unwrap();
        assert_eq!(pretty.log_format, None);
        assert_eq!(jsonl.log_format, Some(render::LogFormat::Jsonl));
        assert_eq!(verbose.log_format, Some(render::LogFormat::PrettyVerbose));
        assert!(verbose.no_color);
        assert_eq!(
            pretty.command().as_std().get_args().collect::<Vec<_>>(),
            jsonl.command().as_std().get_args().collect::<Vec<_>>()
        );
        assert!(Options::parse(["--log-format", "xml", "host"].map(OsString::from)).is_err());
    }

    #[test]
    fn harness_selection_flags_are_removed() {
        for args in [
            ["-t", "codex", "host"],
            ["--type", "pi", "host"],
            ["--backend", "/bin/codex", "host"],
        ] {
            assert!(Options::parse(args.map(OsString::from)).is_err());
        }
    }

    #[test]
    fn destination_validation_rejects_shell_and_option_injection() {
        for destination in [
            "my-server",
            "ssmcp.example",
            "127.0.0.1",
            "[::1]",
            "user@host",
            "user@127.0.0.1",
            "user@[::1]",
            "user@ssmcp-test",
        ] {
            assert!(validate_destination(destination).is_ok());
        }
        for destination in [
            "",
            "-oProxyCommand=id",
            "host;id",
            "host name",
            "host\n",
            "ssh://user@host",
            "user@host;id",
            "-o@host",
            "user@-oProxyCommand=id",
            "user@a@b",
            "user@host\n",
            "@host",
        ] {
            assert!(validate_destination(destination).is_err());
        }
    }

    #[test]
    fn ssh_alias_is_passed_to_openssh_without_inventing_a_username() {
        let options = Options::parse(["-F", "config", "my-server"].map(OsString::from))
            .unwrap()
            .unwrap();
        let command = options.command();
        let args: Vec<_> = command
            .as_std()
            .get_args()
            .map(|v| v.to_string_lossy().to_string())
            .collect();
        assert_eq!(
            &args[args.len() - 6..],
            ["-F", "config", "--", "my-server", "ssmcpd", "attach"]
        );
        assert!(Options::parse(["--list-tools", "my-server"].map(OsString::from)).is_err());
    }

    #[test]
    fn client_names_are_bounded_display_metadata() {
        let options =
            Options::parse(["--name", "My workstation", "alice@host"].map(OsString::from))
                .unwrap()
                .unwrap();
        let info = options.metadata().unwrap();
        assert_eq!(info.name, "My workstation");
        assert!(std::path::Path::new(&info.cwd).is_absolute());
        assert!(!info.hostname.is_empty());
        for bad in ["".into(), "   ".into(), "bad\nname".into(), "a".repeat(129)] {
            assert!(
                Options::parse([
                    OsString::from("--name"),
                    OsString::from(bad),
                    OsString::from("alice@host")
                ])
                .is_err()
            );
        }
    }

    #[test]
    fn session_title_preserves_unicode_task_context_without_becoming_an_ssh_argument() {
        let title = "修复会话重启 · issue #42";
        let options = Options::parse(
            [
                "--ssh",
                "--name",
                "workstation",
                "--title",
                title,
                "user@host",
            ]
            .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        let metadata = options.metadata().unwrap();
        assert_eq!(metadata.name, "workstation");
        assert_eq!(metadata.title.as_deref(), Some(title));
        assert_eq!(
            session_title(&options.session_spec().unwrap())
                .unwrap()
                .as_deref(),
            Some(title)
        );
        assert!(
            !options
                .command()
                .as_std()
                .get_args()
                .any(|arg| arg == title)
        );

        let equals = Options::parse(["--title=修复客户端", "host"].map(OsString::from))
            .unwrap()
            .unwrap();
        assert_eq!(equals.title.as_deref(), Some("修复客户端"));
        let absent = Options::parse(["host"].map(OsString::from))
            .unwrap()
            .unwrap();
        assert!(absent.title.is_none());
        assert!(
            session_title(&absent.session_spec().unwrap())
                .unwrap()
                .is_none()
        );
        assert!(
            serde_json::to_value(absent.metadata().unwrap())
                .unwrap()
                .get("title")
                .is_none()
        );
    }

    #[test]
    fn session_title_reads_saved_display_metadata_without_context_root_validation() {
        let spec = crate::session::SessionSpec {
            name: "fixture".into(),
            cwd: std::env::temp_dir(),
            args: [
                "--context-root",
                "/unused/display/metadata-only",
                "--name",
                "--title",
                "--title=修复客户端",
                "--title",
                "--daemon",
                "--ssh",
                "fixture.invalid",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            watchdog: true,
            reconnect_delay_secs: 5,
        };
        assert_eq!(session_title(&spec).unwrap().as_deref(), Some("--daemon"));
    }

    #[test]
    fn session_title_rejects_missing_blank_controls_and_utf8_byte_overflow() {
        assert!(Options::parse([OsString::from("--title")]).is_err());
        for title in [
            "".to_owned(),
            "  ".to_owned(),
            "bad\ntitle".to_owned(),
            "bad\u{1b}[31mtitle".to_owned(),
            "a".repeat(crate::wire::MAX_TITLE_BYTES + 1),
            "界".repeat(crate::wire::MAX_TITLE_BYTES / 3 + 1),
        ] {
            assert!(
                Options::parse([
                    OsString::from("--title"),
                    OsString::from(title),
                    OsString::from("host"),
                ])
                .is_err()
            );
        }
        let maximum = "a".repeat(crate::wire::MAX_TITLE_BYTES);
        assert!(Options::parse(["--title", &maximum, "host"].map(OsString::from)).is_ok());
    }

    #[test]
    #[cfg(unix)]
    fn session_title_rejects_non_utf8_arguments() {
        use std::os::unix::ffi::OsStringExt;
        assert!(
            Options::parse([
                OsString::from("--title"),
                OsString::from_vec(vec![0xff]),
                OsString::from("host"),
            ])
            .is_err()
        );
    }

    #[test]
    fn current_and_saved_launches_reject_startup_access_grants() {
        let base = Options::parse_new(["owner@relay.example"].map(OsString::from))
            .unwrap()
            .unwrap();
        for flag in ["--allow", "--allow=other@relay.example"] {
            let args = ["owner@relay.example", flag, "other@relay.example"].map(OsString::from);
            assert!(
                Options::parse_new(args.clone())
                    .err()
                    .unwrap()
                    .contains("/allow add")
            );
            let mut saved = base.session_spec().unwrap();
            saved
                .args
                .extend([flag.into(), "other@relay.example".into()]);
            assert!(
                Options::parse_saved(&saved)
                    .err()
                    .unwrap()
                    .contains("/allow add")
            );
            assert!(Options::parse(args).err().unwrap().contains("/allow add"));
        }
    }

    #[test]
    fn ssh_command_enforces_public_keys_without_overriding_host_trust() {
        let options = Options::parse(
            ["-F", "config", "-p", "2222", "-i", "key", "user@alias"].map(OsString::from),
        )
        .unwrap()
        .unwrap();
        let command = options.command();
        let args: Vec<_> = command
            .as_std()
            .get_args()
            .map(|v| v.to_string_lossy().to_string())
            .collect();
        assert!(args.contains(&"PasswordAuthentication=no".into()));
        assert!(args.contains(&"ControlPath=none".into()));
        assert!(args.contains(&"PreferredAuthentications=publickey".into()));
        assert!(
            !args
                .iter()
                .any(|v| v.contains("StrictHostKeyChecking") || v.contains("BatchMode"))
        );
        assert_eq!(
            &args[args.len() - 4..],
            ["--", "user@alias", "ssmcpd", "attach"]
        );
    }
    #[test]
    fn context_roots_are_local_configuration_and_never_ssh_or_backend_arguments() {
        let root = std::env::temp_dir().canonicalize().unwrap();
        let options = Options::parse([
            OsString::from("--context-root"),
            root.clone().into_os_string(),
            OsString::from("--context-root"),
            root.clone().into_os_string(),
            OsString::from("my-server"),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(options.context_roots, vec![root.clone(), root.clone()]);
        assert!(
            !options
                .command()
                .as_std()
                .get_args()
                .any(|arg| arg == root.as_os_str())
        );
        let local = Options::parse([
            OsString::from("--context-root"),
            root.into_os_string(),
            OsString::from("--list-tools"),
        ])
        .unwrap()
        .unwrap();
        assert!(local.list_tools);
        assert_eq!(local.context_roots.len(), 1);
        assert!(
            Options::parse(
                [
                    "-t",
                    "codex",
                    "my-server",
                    "--",
                    "--context-root",
                    "native-option"
                ]
                .map(OsString::from)
            )
            .is_err()
        );
    }

    #[test]
    fn invalid_or_excessive_context_roots_fail_during_option_parsing() {
        for args in [
            vec![OsString::from("--context-root")],
            vec![
                OsString::from("--context-root"),
                OsString::from(""),
                OsString::from("my-server"),
            ],
            vec![
                OsString::from("--context-root"),
                std::env::current_exe().unwrap().into_os_string(),
                OsString::from("my-server"),
            ],
        ] {
            let error = Options::parse(args).err().unwrap();
            assert!(error.contains("--context-root"), "{error}");
        }
        let mut args = Vec::new();
        for _ in 0..9 {
            args.push(OsString::from("--context-root"));
            args.push(std::env::temp_dir().into_os_string());
        }
        args.push(OsString::from("my-server"));
        let error = Options::parse(args).err().unwrap();
        assert!(error.contains("at most 8"), "{error}");
    }
}

#[cfg(test)]
mod named_entry_tests {
    use super::*;

    fn options(args: &[&str]) -> Options {
        Options::parse(args.iter().map(OsString::from))
            .unwrap()
            .unwrap()
    }

    #[test]
    fn username_destination_uses_https_without_ssh_options() {
        let mut options = options(&["Alice@EXAMPLE.com:8443", "--no-browser", "--name", "dev"]);
        assert!(options.destination.is_none());
        assert_eq!(options.server.as_deref(), Some("https://example.com:8443"));
        assert_eq!(options.username.as_deref(), Some("alice"));
        assert!(options.identity.is_none());

        let server = options.server.as_deref().unwrap();
        let username = options.username.as_deref().unwrap();
        options.allow = vec![crate::server_endpoint::allow_principal(username, server).unwrap()];
        let spec = options.session_spec().unwrap();
        assert!(
            spec.args
                .windows(2)
                .any(|args| args == ["--username", "alice"])
        );
        assert!(!spec.args.iter().any(|arg| arg == "--allow"));
        let restored = Options::parse_saved(&spec).unwrap().unwrap();
        assert_eq!(restored.username.as_deref(), Some("alice"));
        assert_eq!(restored.server, options.server);
        assert!(restored.destination.is_none());
        assert!(restored.allow.is_empty());
    }

    #[test]
    fn named_destination_rejects_conflicting_transport_or_identity() {
        for args in [
            vec!["--server", "https://other.example", "alice@example.com"],
            vec!["--username", "bob", "alice@example.com"],
            vec!["--username", "alice", "--ssh", "alice@example.com"],
            vec!["--list-tools", "alice@example.com"],
            vec!["admin@example.com"],
            vec!["alice@example.com/path"],
        ] {
            assert!(
                Options::parse(args.iter().map(OsString::from)).is_err(),
                "{args:?}"
            );
        }
    }

    #[test]
    fn explicit_ssh_and_existing_saved_sessions_preserve_their_transport() {
        for args in [
            vec!["--ssh", "alice@example.com"],
            vec!["-p", "22", "alice@example.com"],
            vec!["--identity", "/tmp/key", "alice@example.com"],
        ] {
            let options = options(&args);
            assert_eq!(options.destination.as_deref(), Some("alice@example.com"));
            assert!(options.server.is_none());
            assert!(options.username.is_none());
        }
        let saved = crate::session::SessionSpec {
            name: "legacy".into(),
            cwd: std::env::current_dir().unwrap(),
            args: vec!["--name".into(), "legacy".into(), "old@host".into()],
            watchdog: true,
            reconnect_delay_secs: 5,
        };
        let restored = Options::parse_saved(&saved).unwrap().unwrap();
        assert_eq!(restored.destination.as_deref(), Some("old@host"));
        assert!(restored.server.is_none());
        assert!(
            restored
                .session_spec()
                .unwrap()
                .args
                .iter()
                .any(|arg| arg == "--ssh")
        );
    }
}

#[cfg(test)]
mod tty_option_tests {
    use super::*;
    #[test]
    fn terminal_selection_survives_saved_sessions_without_entering_ssh_argv() {
        let options =
            Options::parse(["--ssh", "fixture.invalid", "--tty", "kitty"].map(OsString::from))
                .unwrap()
                .unwrap();
        assert_eq!(options.tty.as_deref(), Some("kitty"));
        let saved = options.session_spec().unwrap();
        let restored = Options::parse_saved(&saved).unwrap().unwrap();
        assert_eq!(restored.tty.as_deref(), Some("kitty"));
        let options = Options::parse(
            [
                "--ssh",
                "fixture.invalid",
                "--tty=/tmp/terminal with spaces",
            ]
            .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        assert_eq!(options.tty.as_deref(), Some("/tmp/terminal with spaces"));
        assert!(Options::parse(["--tty"].map(OsString::from)).is_err());
        assert!(Options::parse(["--tty="].map(OsString::from)).is_err());
    }
}
