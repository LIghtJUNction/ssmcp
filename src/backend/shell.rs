//! Independent command jobs with bounded live output retained only in memory.
#[cfg(all(test, target_os = "linux"))]
mod artifact_tests;
#[cfg(target_os = "linux")]
mod artifacts;
mod completion;
#[cfg(all(test, target_os = "linux"))]
mod native_exec_bench;
#[cfg(all(test, target_os = "linux"))]
mod pty_tests;
mod reuse;

use super::{events::EventLog, process::ExecManaged};
#[cfg(unix)]
use crate::command_runtime::{DeadlineError, Driver, JoinHandle, timeout_at as command_timeout};
use crate::output::{Capture, OutputStore};
use crate::runtime::time::ExecutionTiming;
use crate::{pty::Terminal, wire::Operation};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
#[cfg(unix)]
use std::process::Command;
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
#[cfg(windows)]
use tokio::sync::oneshot as command_ready;
#[cfg(test)]
use tokio::time::timeout;
#[cfg(windows)]
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{ChildStdin, Command},
    task::JoinHandle,
};
use tokio::{
    sync::{Mutex as AsyncMutex, Notify, Semaphore, watch},
    time::{Instant, timeout_at},
};
#[cfg(unix)]
use zrun::{io::AsyncFd, sync as command_ready};

#[cfg(unix)]
type ChildStdin = AsyncFd<std::process::ChildStdin>;

#[cfg(unix)]
enum CommandOutput {
    Stdout(AsyncFd<std::process::ChildStdout>),
    Stderr(AsyncFd<std::process::ChildStderr>),
    Pty(crate::observer::pty::Output),
    Empty,
}

#[cfg(unix)]
impl CommandOutput {
    async fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Stdout(pipe) => pipe.read(buffer).await,
            Self::Stderr(pipe) => pipe.read(buffer).await,
            Self::Pty(pty) => pty.read(buffer).await,
            Self::Empty => Ok(0),
        }
    }
}

#[cfg(windows)]
type CommandOutput = Box<dyn AsyncRead + Unpin + Send>;

#[cfg(windows)]
#[derive(Debug)]
enum DeadlineError {
    Elapsed,
}

#[cfg(windows)]
async fn command_timeout<F: std::future::Future>(
    deadline: std::time::Instant,
    future: F,
) -> Result<F::Output, DeadlineError> {
    timeout_at(deadline.into(), future)
        .await
        .map_err(|_| DeadlineError::Elapsed)
}

const DEFAULT_ARTIFACT_BUDGET_BYTES: u64 = 20_000_000_000;
const MAX_JOBS: usize = 32;
const MAX_RETAINED: usize = 128;
const MAX_OUTPUT: usize = 64 * 1024;
const COMPLETED_INLINE_BYTES: usize = 4 * 1024;
const MAX_COMMAND_ARGS: usize = 256;
const MAX_TITLE_CHARS: usize = 160;
const MAX_READ_WAIT: u64 = crate::wire::MAX_OBSERVATION_WAIT_MS;
const MAX_INPUT: usize = 32 * 1024;
const MAX_INPUT_WAIT: u64 = 5_000;
static NEXT_JOB: AtomicU64 = AtomicU64::new(1);
const PID_ROLE: &str = if cfg!(target_os = "linux") {
    "supervisor"
} else {
    "command"
};

struct Output {
    bytes: VecDeque<u8>,
    start: u64,
    end: u64,
    eof: bool,
    read_from_capture: bool,
    capture: Capture,
}
impl Output {
    fn new(store: &Arc<OutputStore>, scope: String) -> Self {
        Self {
            bytes: VecDeque::new(),
            start: 0,
            end: 0,
            eof: false,
            read_from_capture: false,
            capture: store.capture(scope),
        }
    }
    fn append(&mut self, data: &[u8]) {
        let _ = self.capture.push(data);
        let retained = &data[data.len().saturating_sub(MAX_OUTPUT)..];
        let excess = (self.bytes.len() + retained.len()).saturating_sub(MAX_OUTPUT);
        self.bytes.drain(..excess);
        self.bytes.extend(retained);
        self.end = self.end.saturating_add(data.len() as u64);
        self.start = self.end.saturating_sub(self.bytes.len() as u64);
    }
    fn metadata(&self) -> Value {
        json!({"start_cursor":self.start,"next_cursor":self.end,"truncated":self.start>0,
            "eof":self.eof,"artifact":self.capture.metadata(),"error":self.capture.error()})
    }
    fn read(&self, cursor: u64, limit: usize) -> Result<(Vec<u8>, u64, bool), String> {
        if cursor > self.end {
            return Err("output cursor is ahead of the stream".into());
        }
        if self.read_from_capture {
            let data = self.capture.read_range(cursor, limit)?;
            let next = cursor + data.len() as u64;
            return Ok((data, next, false));
        }
        let next = cursor.max(self.start);
        let offset = (next - self.start) as usize;
        let data: Vec<u8> = self
            .bytes
            .iter()
            .skip(offset)
            .take(limit)
            .copied()
            .collect();
        let next = next + data.len() as u64;
        Ok((data, next, cursor < self.start))
    }
    fn finish(&mut self, error: Option<String>) {
        if let Some(error) = error {
            self.capture.fail(error);
        }
        // Successful completed jobs can read their full capture directly. Keep
        // tiny output inline; larger output uses the shared bounded memory store.
        // A failed capture keeps the live tail and its explicit error metadata.
        if self.capture.error().is_none() && self.capture.bytes() > COMPLETED_INLINE_BYTES as u64 {
            let _ = self.capture.spill();
        }
        let archived = self.capture.finish().is_ok() && self.capture.bytes() == self.end;
        if archived {
            self.read_from_capture = true;
            self.start = 0;
            self.bytes = VecDeque::new();
        }
        self.eof = true;
    }
}
#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum InputMode {
    #[default]
    Null,
    Pipe,
}
impl InputMode {
    fn label(self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Pipe => "pipe",
        }
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Pipes,
    Pty,
}

struct PtyStart {
    id: String,
    command: Vec<String>,
    title: Option<String>,
    cwd: PathBuf,
    env: HashMap<String, String>,
    timeout_ms: u64,
    size: Option<(u16, u16)>,
    live: bool,
    compatibility_limit: bool,
}

struct State {
    running: bool,
    usage: Option<super::process::ResourceUsage>,
    #[cfg(target_os = "linux")]
    memory: super::command_memory::Receipt,
    #[cfg(target_os = "linux")]
    tree_reaped: bool,
    exit_code: Option<i32>,
    exit_signal: Option<i32>,
    cancelled: bool,
    timed_out: bool,
    error: Option<String>,
    finished: Option<Instant>,
    stdin_open: bool,
    stdin_written: u64,
    stdout: Output,
    stderr: Output,
}
struct Job {
    /// Bound once after successful native spawn; observers cannot retag it.
    creator: crate::runtime::call_scope::Source,
    id: String,
    pid: u32,
    command: Vec<String>,
    title: Option<String>,
    cwd: PathBuf,
    timing: ExecutionTiming,
    state: Mutex<State>,
    output_changed: Arc<Notify>,
    completed: Arc<Notify>,
    cancel: watch::Sender<bool>,
    input_mode: InputMode,
    stdin: AsyncMutex<Option<ChildStdin>>,
    input_stopped: watch::Sender<bool>,
    observation: Mutex<Option<crate::observer::Lease>>,
    output_mode: &'static str,
    tty_slot: Option<usize>,
    terminal: Option<Arc<Terminal>>,
    #[cfg(target_os = "linux")]
    artifacts: Option<Mutex<artifacts::Artifacts>>,
    #[cfg(target_os = "linux")]
    temporary_artifacts: bool,
}
impl Job {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn snapshot_locked(&self, state: &State) -> Value {
        let through = state.finished.unwrap_or_else(Instant::now).into_std();
        #[cfg(target_os = "linux")]
        let (exceeded, limit, peak, cleanup) = (
            state.memory.exceeded,
            state.memory.limit,
            state.memory.peak,
            state.memory.cleanup_error.as_deref(),
        );
        #[cfg(not(target_os = "linux"))]
        let (exceeded, limit, peak, cleanup) = (false, None::<u64>, None::<u64>, None::<&str>);
        json!({"job_id":self.id,"id":self.id,"pid":self.pid,"pid_role":if self.terminal.is_some() {"command"} else {PID_ROLE},"command":self.command,"title":self.title,"cwd":self.cwd,
            "state":if state.running {"running"} else if state.cancelled {"cancelled"} else if state.timed_out {"timed_out"} else if state.error.is_some() {"failed"} else {"completed"},
            "running":state.running,"exit_code":state.exit_code,"exit_signal":state.exit_signal,"cancelled":state.cancelled,
            "timed_out":state.timed_out,"error":state.error,
            "memory_limit_exceeded":exceeded,"memory_limit_bytes":limit,"memory_peak_bytes":peak,"memory_cleanup_error":cleanup,
            "duration_ms":self.timing.elapsed_ms(through),
            "timeout_ms":self.timing.timeout_ms(),
            "remaining_ms":if state.running {self.timing.remaining_ms(through)} else {None},
            "deadline_clock":"monotonic",
            "mode":if self.terminal.is_some() {"pty"} else {"pipes"},
            "output_mode":self.output_mode,"tty_slot":self.tty_slot,
            "stdin":self.input_snapshot(state),
            "stdout":self.terminal.as_ref().map_or_else(|| state.stdout.metadata(), |terminal| terminal.output_snapshot()),
            "stderr":state.stderr.metadata()})
    }
    fn snapshot(&self) -> Value {
        self.snapshot_locked(&self.state())
    }
    fn summary_locked(&self, state: &State) -> Value {
        let through = state.finished.unwrap_or_else(Instant::now).into_std();
        let status = if state.running {
            "running"
        } else if state.cancelled {
            "cancelled"
        } else if state.timed_out {
            "timed_out"
        } else if state.error.is_some() {
            "failed"
        } else if state.exit_code.is_some() || state.exit_signal.is_some() {
            // Match exec's process-completion label; retain the actual exit result.
            "completed"
        } else {
            "unknown"
        };
        json!({"job_id":self.id,"id":self.id,"pid":self.pid,
            "pid_role":if self.terminal.is_some() {"command"} else {PID_ROLE},
            "title":self.title,"cwd":self.cwd,"state":status,
            "running":state.running,"exit_code":state.exit_code,"exit_signal":state.exit_signal,
            "cancelled":state.cancelled,"timed_out":state.timed_out,"error":state.error,
            "duration_ms":self.timing.elapsed_ms(through),"timeout_ms":self.timing.timeout_ms(),
            "mode":if self.terminal.is_some() {"pty"} else {"pipes"},"command_omitted":true})
    }
    #[cfg(target_os = "linux")]
    fn add_artifact_result(&self, result: &mut Value, caller: &crate::runtime::call_scope::Source) {
        if let Some(artifacts) = &self.artifacts
            && same_artifact_owner(&self.creator, caller)
        {
            result["artifacts"] = artifacts.lock().unwrap_or_else(|e| e.into_inner()).sample();
        }
    }

    async fn result_snapshot(
        self: &Arc<Self>,
        caller: crate::runtime::call_scope::Source,
    ) -> Result<Value, String> {
        #[cfg(target_os = "linux")]
        if self.artifacts.is_some() && same_artifact_owner(&self.creator, &caller) {
            let job = self.clone();
            return tokio::task::spawn_blocking(move || {
                let mut result = job.snapshot();
                job.add_artifact_result(&mut result, &caller);
                result
            })
            .await
            .map_err(|err| format!("could not sample task artifacts: {err}"));
        }
        #[cfg(not(target_os = "linux"))]
        let _ = caller;
        Ok(self.snapshot())
    }

    fn input_snapshot(&self, state: &State) -> Value {
        json!({"mode":if self.terminal.is_some() {"pty"} else {self.input_mode.label()},
            "open":state.stdin_open,
            "bytes_written":self.terminal.as_ref().map_or(state.stdin_written, |terminal| terminal.input_bytes())})
    }
    fn stop_input(&self) {
        self.state().stdin_open = false;
        self.input_stopped.send_replace(true);
        self.output_changed.notify_waiters();
    }
    fn write_result(
        &self,
        written: usize,
        requested: usize,
        timed_out: bool,
        error: Option<String>,
    ) -> Value {
        let state = self.state();
        json!({"job_id":self.id,"written":written,"requested_bytes":requested,
            "remaining_bytes":requested-written,"timed_out":timed_out,"error":error,
            "closed":!state.stdin_open,"stdin":self.input_snapshot(&state)})
    }
}
fn reuse_receipt(job: &Job, status: &str) -> Value {
    let mut result = job.snapshot();
    result["reuse"] = json!({"status":status});
    result
}

#[cfg(target_os = "linux")]
fn same_artifact_owner(
    owner: &crate::runtime::call_scope::Source,
    caller: &crate::runtime::call_scope::Source,
) -> bool {
    let (Some(owner), Some(caller)) = (&owner.call, &caller.call) else {
        return false;
    };
    owner.thread().is_some()
        && owner.thread() == caller.thread()
        && owner.connection() == caller.connection()
        && matches!((owner.attribution(), caller.attribution()), (Some(a), Some(b))
            if a.account.subject == b.account.subject && a.account.provider == b.account.provider)
}

#[derive(Default)]
struct Registry {
    jobs: HashMap<String, Arc<Job>>,
    selected: String,
    closed: bool,
    #[cfg(target_os = "linux")]
    retired_temporary: VecDeque<Arc<Job>>,
}

impl Registry {
    fn forget(&mut self, id: &str) -> bool {
        let Some(_job) = self.jobs.remove(id) else {
            return false;
        };
        if _job.terminal.is_some() {
            if self.selected == id {
                self.selected = "main".into();
                crate::client::terminal::select_session("main");
            }
            crate::client::terminal::close_session(id);
        }
        #[cfg(target_os = "linux")]
        if _job.temporary_artifacts {
            if self.retired_temporary.len() == MAX_RETAINED
                && let Some(old) = self.retired_temporary.pop_front()
            {
                eprintln!(
                    "ssmcp: preserving temporary artifacts for job {} (retired queue full)",
                    old.id
                );
            }
            self.retired_temporary.push_back(_job);
        }
        true
    }
}

#[derive(Clone, PartialEq, Eq)]
struct InteractiveShell {
    preference: crate::platform::ShellPreference,
    current: PathBuf,
    live: bool,
}

pub struct Shell {
    root: PathBuf,
    workbench: std::sync::OnceLock<Arc<crate::session::workbench::Workbench>>,
    output: Arc<OutputStore>,
    namespace: String,
    registry: Mutex<Registry>,
    slots: Arc<Semaphore>,
    reuse: reuse::Cache,
    events: Arc<EventLog>,
    observer: Option<Arc<crate::observer::Pool>>,
    interactive_shell: Mutex<Option<InteractiveShell>>,
}
impl Shell {
    pub(crate) fn bind_workbench(
        &self,
        workbench: Arc<crate::session::workbench::Workbench>,
    ) -> Result<(), String> {
        self.workbench
            .set(workbench)
            .map_err(|_| "Session already initialized".into())
    }

    pub(crate) fn workbench(&self) -> Option<&crate::session::workbench::Workbench> {
        self.workbench.get().map(Arc::as_ref)
    }

    pub(crate) fn cwd(&self) -> PathBuf {
        self.workbench()
            .map_or_else(|| self.root.clone(), |view| view.cwd())
    }

    pub fn new() -> Arc<Self> {
        Self::with_workspace(
            std::env::current_dir().expect("shell startup directory is unavailable"),
            OutputStore::new_connection().expect("shell output store is unavailable"),
        )
        .expect("shell workspace is unavailable")
    }

    pub fn with_workspace(root: PathBuf, output: Arc<OutputStore>) -> Result<Arc<Self>, String> {
        let root = root
            .canonicalize()
            .map_err(|error| format!("invalid execution workspace: {error}"))?;
        if !root.is_dir() {
            return Err("execution workspace must be a directory".into());
        }
        let mut nonce = [0u8; 16];
        crate::platform::random_bytes(&mut nonce).map_err(|error| error.to_string())?;
        let namespace = crate::hex::encode(nonce);
        let events = EventLog::with_output("shell", output.clone());
        Ok(Arc::new(Self {
            root,
            observer: output.observer(),
            interactive_shell: Mutex::new(None),
            output,
            namespace,
            workbench: std::sync::OnceLock::new(),
            registry: Mutex::new(Registry::default()),
            slots: Arc::new(Semaphore::new(MAX_JOBS)),
            reuse: reuse::Cache::default(),
            events,
        }))
    }
    pub fn with_terminal(
        shell: &Path,
        root: PathBuf,
        output: Arc<OutputStore>,
    ) -> crate::Result<Arc<Self>> {
        if !shell.is_absolute() {
            return Err("shell must be an absolute path".into());
        }
        Self::with_shell_preference(crate::platform::ShellPreference::exact(shell), root, output)
    }

    pub(crate) fn with_shell_preference(
        preference: crate::platform::ShellPreference,
        root: PathBuf,
        output: Arc<OutputStore>,
    ) -> crate::Result<Arc<Self>> {
        let manager = Self::with_workspace(root, output)?;
        manager.start_main(preference, true)?;
        Ok(manager)
    }

    pub(crate) fn start_main(
        &self,
        preference: crate::platform::ShellPreference,
        live: bool,
    ) -> crate::Result<()> {
        let (current, job) = preference.select(|shell| {
            self.spawn_pty(
                PtyStart {
                    id: "main".into(),
                    command: interactive_command(shell),
                    title: Some("main".into()),
                    cwd: self.root.clone(),
                    env: crate::platform::launcher_environment(shell),
                    timeout_ms: 0,
                    size: None,
                    live,
                    compatibility_limit: false,
                },
                crate::runtime::call_scope::Source::capture(),
            )
        })?;
        *self.interactive_shell.lock().unwrap() = Some(InteractiveShell {
            preference,
            current,
            live,
        });
        self.registry().selected = job.id.clone();
        Ok(())
    }

    fn shell_selection(&self) -> Result<InteractiveShell, String> {
        self.interactive_shell
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "connection has no interactive shell".into())
    }

    pub(crate) fn shell_path(&self) -> Result<PathBuf, String> {
        let selection = self.shell_selection()?;
        if crate::platform::is_executable(&selection.current) {
            return Ok(selection.current);
        }
        let (current, ()) = selection.preference.select(|_| Ok(()))?;
        self.record_current_shell(&selection, &current);
        Ok(current)
    }

    pub(crate) fn change_shell(
        &self,
        preference: crate::platform::ShellPreference,
        persist: impl FnOnce() -> crate::Result<()>,
    ) -> crate::Result<PathBuf> {
        let (current, ()) = preference.select(|_| Ok(()))?;
        let mut selection = self.interactive_shell.lock().unwrap();
        let active = selection
            .as_mut()
            .ok_or("connection has no interactive shell")?;
        persist()?;
        active.preference = preference;
        active.current.clone_from(&current);
        Ok(current)
    }

    fn record_current_shell(&self, selection: &InteractiveShell, current: &Path) {
        let mut active = self.interactive_shell.lock().unwrap();
        if let Some(active) = active.as_mut().filter(|active| *active == selection) {
            active.current = current.to_owned();
        }
    }

    fn next_job_id(&self) -> String {
        format!(
            "{}-{:x}",
            self.namespace,
            NEXT_JOB.fetch_add(1, Ordering::Relaxed)
        )
    }

    fn spawn_pty(
        &self,
        args: PtyStart,
        creator: crate::runtime::call_scope::Source,
    ) -> Result<Arc<Job>, String> {
        let permit = self.slots.clone().try_acquire_owned().map_err(|_| {
            format!("at most {MAX_JOBS} commands may run at once; wait or cancel an existing job")
        })?;
        let started = std::time::Instant::now();
        let deadline = (args.timeout_ms != 0)
            .then(|| {
                started
                    .checked_add(Duration::from_millis(args.timeout_ms))
                    .ok_or("timeout_ms cannot be represented by the execution clock")
            })
            .transpose()?;
        let timing = ExecutionTiming { started, deadline };
        let mut registry = self.registry();
        if registry.closed {
            return Err("shell command manager is closed".into());
        }
        if args.compatibility_limit
            && registry
                .jobs
                .values()
                .filter(|job| job.terminal.is_some())
                .count()
                >= crate::terminals::MAX_TERMINALS
        {
            return Err(format!(
                "at most {} terminal jobs may be retained; close an existing terminal",
                crate::terminals::MAX_TERMINALS
            ));
        }
        if registry.jobs.contains_key(&args.id) {
            return Err("job ID already exists".into());
        }
        let evicted = if registry.jobs.len() >= MAX_RETAINED {
            registry
                .jobs
                .values()
                .filter(|job| job.id != "main" && !job.state().running)
                .min_by_key(|job| job.timing.started)
                .map(|job| job.id.clone())
        } else {
            None
        };
        let events = self.events.clone();
        let source = creator.clone();
        let event_id = args.id.clone();
        let live = args.live;
        let output_event: crate::pty::OutputEvent = Arc::new(move |offset, bytes| {
            let event = json!({"type":"exec.stdout","job_id":event_id,
                "method":"command/exec/outputDelta","params":{"deltaBase64":STANDARD.encode(bytes),
                    "stream":"stdout","processId":event_id,"offset":offset,"next_offset":offset+bytes.len() as u64}});
            if live {
                events.push_live_terminal_bytes(event, source.clone());
            } else {
                events.push_scoped(event, source.clone());
            }
        });
        #[cfg(target_os = "linux")]
        let mut memory = super::command_memory::CommandMemory::for_job()
            .map_err(|error| format!("could not enforce PTY task memory ceiling: {error}"))?;
        crate::client::terminal::register_session(
            &args.id,
            args.title.as_deref().unwrap_or(&args.id),
        );
        let terminal = match Terminal::spawn_job(
            crate::pty::JobConfig {
                command: &args.command,
                cwd: &args.cwd,
                env: &args.env,
                id: &args.id,
                size: args.size,
                live: args.live,
                output_event: Some(output_event),
                #[cfg(target_os = "linux")]
                memory: memory.as_ref(),
            },
            self.output.clone(),
        ) {
            Ok(terminal) => terminal,
            Err(error) => {
                crate::client::terminal::close_session(&args.id);
                return Err(format!("could not start PTY command: {error}"));
            }
        };
        let (cancel, cancel_rx) = watch::channel(false);
        let (input_stopped, _) = watch::channel(false);
        let mut stderr = Output::new(&self.output, format!("job:{}:stderr", args.id));
        stderr.finish(None);
        let job = Arc::new(Job {
            creator,
            id: args.id.clone(),
            pid: terminal.pid(),
            command: args.command,
            title: args.title,
            cwd: args.cwd,
            timing,
            state: Mutex::new(State {
                usage: None,
                #[cfg(target_os = "linux")]
                memory: memory
                    .as_ref()
                    .map_or_else(Default::default, |m| m.initial_receipt()),
                running: true,
                #[cfg(target_os = "linux")]
                tree_reaped: false,
                exit_code: None,
                exit_signal: None,
                cancelled: false,
                timed_out: false,
                error: None,
                finished: None,
                stdin_open: true,
                stdin_written: 0,
                stdout: Output::new(&self.output, format!("job:{}:unused", args.id)),
                stderr,
            }),
            output_changed: terminal.changed(),
            completed: Arc::new(Notify::new()),
            cancel,
            input_mode: InputMode::Null,
            stdin: AsyncMutex::new(None),
            input_stopped,
            observation: Mutex::new(None),
            output_mode: "pty",
            tty_slot: None,
            terminal: Some(terminal.clone()),
            #[cfg(target_os = "linux")]
            artifacts: None,
            #[cfg(target_os = "linux")]
            temporary_artifacts: false,
        });
        let (ready, start) = command_ready::channel::<Option<crate::worker::NativeCommandLog>>();
        let events = self.events.clone();
        let worker = job.clone();
        let supervise = async move {
            let Ok(worker_command) = start.await else {
                return;
            };
            let observe = completion::observe(terminal.wait_exit(), cancel_rx, timing.deadline);
            #[cfg(target_os = "linux")]
            let outcome = match memory.as_mut() {
                Some(m) => m.observe(observe).await,
                None => observe.await,
            };
            #[cfg(not(target_os = "linux"))]
            let outcome = observe.await;
            worker.stop_input();
            #[cfg(target_os = "linux")]
            let memory = match memory {
                Some(m) => m.finish().await,
                None => Default::default(),
            };
            terminal.shutdown().await;
            {
                let mut state = worker.state();
                drop(permit);
                state.running = false;
                #[cfg(target_os = "linux")]
                {
                    state.memory = memory;
                }
                state.exit_code = outcome.code;
                state.cancelled = outcome.cancelled;
                state.timed_out = outcome.timed_out;
                state.error = outcome.error;
                state.exit_signal = outcome.signal;
                state.finished = Some(Instant::now());
            }
            let status = if outcome.cancelled {
                "cancelled".to_owned()
            } else if outcome.timed_out {
                "timed out".to_owned()
            } else if let Some(error) = &worker.state().error {
                format!("failed: {error}")
            } else if let Some(code) = outcome.code {
                format!("exit {code}")
            } else if let Some(signal) = outcome.signal {
                format!("signal {signal}")
            } else {
                "finished without a reported exit status".into()
            };
            if let Some(command) = worker_command {
                command.finish(&status);
            }
            let mut snapshot = worker.snapshot();
            snapshot["type"] = json!("exec.exited");
            worker.creator.report_task_failure(&snapshot);
            events.push_scoped(snapshot, worker.creator.clone());
            worker.output_changed.notify_waiters();
            worker.completed.notify_waiters();
        };
        #[cfg(target_os = "linux")]
        if let Err(error) = command_task(supervise) {
            crate::client::terminal::close_session(&job.id);
            return Err(format!("could not supervise PTY command: {error}"));
        }
        #[cfg(not(target_os = "linux"))]
        tokio::spawn(supervise);
        if let Some(id) = &evicted {
            registry.forget(id);
        }
        registry.jobs.insert(job.id.clone(), job.clone());
        drop(registry);
        let worker_command = crate::worker::native_command_started(
            &job.creator,
            &job.id,
            &job.command,
            job.title.as_deref(),
        );
        let mut started = job.snapshot();
        started["type"] = json!("exec.started");
        self.events
            .push_execution(started, job.creator.clone(), timing);
        let _ = ready.send(worker_command);
        Ok(job)
    }

    pub fn get(&self, id: &str) -> Result<Arc<Terminal>, String> {
        self.job(id)?
            .terminal
            .clone()
            .ok_or_else(|| "job is not a PTY".into())
    }

    pub fn primary(&self) -> Arc<Terminal> {
        self.get("main")
            .expect("main terminal exists until shutdown")
    }

    pub(crate) fn selected_id(&self) -> String {
        self.registry().selected.clone()
    }

    pub fn selected(&self) -> Arc<Terminal> {
        let registry = self.registry();
        registry
            .jobs
            .get(&registry.selected)
            .and_then(|job| job.terminal.clone())
            .expect("selected terminal exists")
    }

    pub fn cycle(&self) -> Result<(), String> {
        let mut registry = self.registry();
        if registry.closed {
            return Err("shell command manager is closed".into());
        }
        let mut ids: Vec<_> = registry
            .jobs
            .values()
            .filter(|job| job.terminal.is_some())
            .map(|job| job.id.clone())
            .collect();
        ids.sort();
        if ids.is_empty() {
            return Err("no terminal jobs".into());
        }
        let current = ids
            .iter()
            .position(|id| id == &registry.selected)
            .unwrap_or(0);
        registry.selected = ids[(current + 1) % ids.len()].clone();
        crate::client::terminal::select_session(&registry.selected);
        Ok(())
    }

    pub async fn resize_all(&self, rows: u16, cols: u16) -> Result<(), String> {
        let jobs: Vec<_> = self
            .registry()
            .jobs
            .values()
            .filter(|job| job.terminal.is_some())
            .cloned()
            .collect();
        for job in jobs {
            let terminal = job.terminal.as_ref().unwrap();
            let running = job.state().running;
            if running
                && let Err(error) = terminal.perform(Operation::Resize { rows, cols }).await
                && terminal.perform(Operation::Status {}).await?["running"] == true
            {
                return Err(error);
            }
        }
        Ok(())
    }

    async fn terminal_snapshot(&self, job: &Job) -> Result<Value, String> {
        let terminal = job.terminal.as_ref().ok_or("job is not a PTY")?;
        let mut result = terminal.perform(Operation::Status {}).await?;
        result["running"] = json!(job.state().running);
        result["job_id"] = json!(job.id);
        result["terminal_id"] = json!(job.id);
        result["name"] = json!(job.title.as_deref().unwrap_or(&job.id));
        result["cwd"] = json!(job.cwd);
        result["cwd_kind"] = json!("startup");
        result["selected"] = json!(self.registry().selected == job.id);
        Ok(result)
    }

    async fn terminal_call(
        &self,
        name: &str,
        args: Value,
        creator: crate::runtime::call_scope::Source,
    ) -> Result<Value, String> {
        match name {
            "terminal.open" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Open {
                    name: Option<String>,
                    cwd: Option<PathBuf>,
                    #[serde(default)]
                    select: bool,
                }
                let args: Open = parse(args)?;
                if args.name.as_ref().is_some_and(|name| {
                    name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control)
                }) {
                    return Err(
                        "terminal name must contain 1..=128 UTF-8 bytes and no control characters"
                            .into(),
                    );
                }
                let selection = self.shell_selection()?;
                let requested = args.cwd.unwrap_or_else(|| self.cwd());
                let cwd = if requested.is_absolute() {
                    requested
                } else {
                    self.root.join(requested)
                }
                .canonicalize()
                .map_err(|error| format!("invalid terminal cwd: {error}"))?;
                if !cwd.is_dir() || !cwd.starts_with(&self.root) {
                    return Err("terminal cwd must be an existing directory inside the authorized workspace".into());
                }
                if self
                    .registry()
                    .jobs
                    .values()
                    .filter(|job| job.terminal.is_some())
                    .count()
                    >= crate::terminals::MAX_TERMINALS
                {
                    return Err(format!(
                        "at most {} terminal jobs may be retained; close an existing terminal",
                        crate::terminals::MAX_TERMINALS
                    ));
                }
                let (current, job) = selection.preference.select(|shell| {
                    self.spawn_pty(
                        PtyStart {
                            id: self.next_job_id(),
                            command: interactive_command(shell),
                            title: args.name.clone(),
                            cwd: cwd.clone(),
                            env: crate::platform::launcher_environment(shell),
                            timeout_ms: 0,
                            size: None,
                            live: selection.live,
                            compatibility_limit: true,
                        },
                        creator.clone(),
                    )
                })?;
                self.record_current_shell(&selection, &current);
                if args.select {
                    let mut registry = self.registry();
                    if registry.closed || !registry.jobs.contains_key(&job.id) {
                        return Err("terminal was closed before selection".into());
                    }
                    registry.selected = job.id.clone();
                    crate::client::terminal::select_session(&job.id);
                }
                self.terminal_snapshot(&job).await
            }
            "terminal.list" => {
                empty(args)?;
                let (mut jobs, selected) = {
                    let registry = self.registry();
                    (
                        registry
                            .jobs
                            .values()
                            .filter(|job| job.terminal.is_some())
                            .cloned()
                            .collect::<Vec<_>>(),
                        registry.selected.clone(),
                    )
                };
                jobs.sort_by(|a, b| a.id.cmp(&b.id));
                let mut terminals = Vec::with_capacity(jobs.len());
                for job in jobs {
                    terminals.push(self.terminal_snapshot(&job).await?);
                }
                Ok(
                    json!({"terminals":terminals,"selected":selected,"default_terminal_id":"main",
                    "max_terminals":crate::terminals::MAX_TERMINALS}),
                )
            }
            "terminal.select" => {
                let id = terminal_id(args)?;
                let job = self.job(&id)?;
                if job.terminal.is_none() {
                    return Err("job is not a PTY".into());
                }
                {
                    let mut registry = self.registry();
                    if registry.closed || !registry.jobs.contains_key(&id) {
                        return Err("terminal was closed before selection".into());
                    }
                    registry.selected = id.clone();
                    crate::client::terminal::select_session(&id);
                }
                self.terminal_snapshot(&job).await
            }
            "terminal.close" => {
                let id = terminal_id(args)?;
                protect_main(&id)?;
                let job = self.registry().jobs.get(&id).cloned();
                if let Some(job) = &job {
                    if job.terminal.is_none() {
                        return Err("job is not a PTY".into());
                    }
                    job.cancel.send_replace(true);
                    wait_finished(job, Some(Instant::now() + Duration::from_secs(8))).await;
                    if job.state().running {
                        return Err(
                            "terminal cleanup is still pending; observe the original job_id".into(),
                        );
                    }
                    self.registry().forget(&id);
                }
                Ok(
                    json!({"job_id":id,"terminal_id":id,"closed":job.is_some(),"selected":self.registry().selected}),
                )
            }
            _ => {
                let mut args = args
                    .as_object()
                    .cloned()
                    .ok_or("terminal arguments must be an object")?;
                let id = match args.remove("terminal_id") {
                    None => "main".to_owned(),
                    Some(Value::String(id)) if valid_terminal_id(&id) => id,
                    _ => {
                        return Err(
                            "terminal_id must be a nonempty string of at most 128 bytes".into()
                        );
                    }
                };
                let job = self.job(&id)?;
                let terminal = job.terminal.as_ref().ok_or("job is not a PTY")?;
                let operation = crate::backend::terminal_operation(name, Value::Object(args))?;
                let mut result = terminal.perform(operation).await?;
                if result.get("running").is_some() {
                    result["running"] = json!(job.state().running);
                }
                result["job_id"] = json!(id);
                result["terminal_id"] = json!(id);
                Ok(result)
            }
        }
    }

    pub fn management_tools() -> Vec<Value> {
        let id = json!({"terminal_id":{"type":"string","minLength":1,"maxLength":128}});
        vec![
            tool(
                "terminal.open",
                "Compatibility entry point. On Linux prefer ssmcp.exec.start with mode:'pty' and explicit interactive-shell argv. This creates one job in the shared exec registry; terminal_id and job_id identify the same physical PTY. Existing portable terminals remain supported here.",
                json!({"name":{"type":"string","minLength":1,"maxLength":128},
                    "cwd":{"type":"string","description":"Existing directory inside this session's workspace; defaults to the current session directory."},
                    "select":{"type":"boolean","default":false,"description":"Mark this terminal as selected for interactive frontends. The built-in dashboard remains an audit interface and keeps keyboard input for navigation."}}),
                &[],
                false,
            ),
            tool(
                "terminal.list",
                "Compatibility terminal-only view of ssmcp.exec.list, including selection for existing interactive frontends. terminal_id equals job_id; calls without terminal_id target the protected main job.",
                json!({}),
                &[],
                true,
            ),
            tool(
                "terminal.select",
                "Compatibility selection control for existing interactive frontends. This changes the selected PTY job in the shared exec registry without starting another process; exec.write with the job_id provides explicit input.",
                id.clone(),
                &["terminal_id"],
                false,
            ),
            tool(
                "terminal.close",
                "Compatibility combined cancel-and-forget for one additional PTY job. Prefer exec.cancel then exec.forget. Repeated closes are harmless; the main job ends only with the client connection.",
                id,
                &["terminal_id"],
                false,
            ),
        ]
    }
    fn registry(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(|e| e.into_inner())
    }
    #[cfg(all(test, unix))]
    pub(crate) fn observe_projection(
        &self,
    ) -> std::sync::mpsc::Receiver<super::events::ProjectedEvent> {
        self.events.observe_projection()
    }

    pub fn audit(&self, event: Value) {
        self.events.push(event);
    }

    pub fn tools() -> Vec<Value> {
        let id = json!({"job_id":{"type":"string","minLength":1,"maxLength":128}});
        vec![
            tool(
                "ssmcp.exec.start",
                "Start an independent argv command immediately and return job_id. Supply a short title describing the purpose of complex inline scripts; it labels the command without changing execution. Commands run concurrently, survive code_mode completion, and stop when this client disconnects or reloads. No model is invoked. mode:'pty' starts a real Linux controlling terminal for stdin/stdout/stderr with merged output; mode:'pipes' forces pipes. Omitted mode preserves legacy --tty output observation. Native macOS/Windows terminals remain available through the compatibility interface; explicit exec PTY currently requires Linux.",
                json!({"command":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":MAX_COMMAND_ARGS},
                    "title":{"type":"string","minLength":1,"maxLength":MAX_TITLE_CHARS,"description":"Optional display-only purpose, such as Check deployment status. At most 160 Unicode characters; surrounding whitespace is trimmed, blank titles and control or line-separator characters are rejected. Does not change argv, cwd, permissions or job identity."},
                    "cwd":{"type":"string","description":"Existing directory inside the authorized workspace. Relative arguments resolve from its root; omit cwd to use the current session directory."},
                    "env":{"type":"object","additionalProperties":{"type":"string"}},
                    "reuse":{"type":"object","additionalProperties":false,"required":["input_version"],
                        "description":"Opt in only for a repeatable, read-only pipe command. The verified thread may receive the same job_id for matching argv, directory, environment and input version; cancellation affects that shared job. Change input_version whenever inputs change. Defaults to independent execution when omitted.",
                        "properties":{"input_version":{"type":"string","minLength":1,"maxLength":128,"description":"Caller version of all external inputs, at most 128 UTF-8 bytes."},
                            "ttl_ms":{"type":"integer","minimum":0,"maximum":reuse::MAX_TTL.as_millis() as u64,"default":0,"description":"Maximum age of a successful complete result after exit; zero shares only in-flight execution."}}},
                    "managed_workspace":{"type":"boolean","default":false,"description":"Run a verified Agent pipe job in a fresh project .ssmcp/tmp/jobs directory. Omit cwd. SSMCP_PROJECT_ROOT is the authorized project path. Its contents are task-exclusive temporary output, retained until the job is forgotten or the session ends. Ordinary commands use their requested project cwd."},
                    "track_artifacts":{"type":"boolean","default":false,"description":format!("Enable Linux task artifact tracking for a verified Agent. Sets the job's TMPDIR and SSMCP_ARTIFACT_DIR. Default soft limit when enabled: {DEFAULT_ARTIFACT_BUDGET_BYTES} logical bytes.")},
                    "artifact_budget_bytes":{"type":"integer","minimum":1,"description":"Custom logical-byte soft limit. Providing a positive value also enables tracking for compatibility."},
                    "temporary_artifacts":{"type":"boolean","default":false,"description":"Allocate disposable, task-exclusive output under .ssmcp/tmp/jobs while preserving the requested cwd. Successful released jobs are eligible for bounded periodic or shutdown cleanup."},
                    "mode":{"type":"string","enum":["pipes","pty"],"description":"Explicit pipes or full controlling PTY. Omission preserves legacy observation. PTY currently requires Linux."},
                    "rows":{"type":"integer","minimum":1,"maximum":1000,"description":"Initial PTY rows; only with mode:pty."},
                    "cols":{"type":"integer","minimum":1,"maximum":1000,"description":"Initial PTY columns; only with mode:pty."},
                    "stdin":{"enum":["null","pipe"],"type":"string","default":"null","description":"Pipe jobs only: null delivers EOF immediately; pipe enables exec.write and close_stdin. Omit stdin entirely for mode:pty."},
                    "timeout_ms":{"type":"integer","minimum":0,"default":0,"description":"0 means no execution deadline. A nonzero deadline terminates the command."}}),
                &["command"],
                false,
            ),
            tool(
                "ssmcp.exec.list",
                "List running and recently completed jobs. With no options, returns full snapshots in job_id order. An explicit limit selects the most recently started matching jobs, newest first. Compact records omit commands and output metadata; use exec.status for full details. Option requests also report matched, returned and has_more. Keeps the latest 128 jobs; running jobs are never evicted.",
                json!({"limit":{"type":"integer","minimum":1,"maximum":MAX_RETAINED,"description":"Return at most this many matching jobs, ordered by actual start time, newest first. Omit to retain all matching jobs in job_id order."},
                    "running_only":{"type":"boolean","default":false,"description":"Filter to jobs observed running before applying limit. Leave false when recovering a start receipt: a short command may already have completed."},
                    "compact":{"type":"boolean","default":false,"description":"Return identity, title, cwd, execution state and exit information without argv or output metadata. command_omitted is true; unknown means no final result was observed."}}),
                &[],
                true,
            ),
            tool(
                "ssmcp.exec.status",
                "Read a job state, exit code, output cursors and full-output artifact metadata.",
                id.clone(),
                &["job_id"],
                true,
            ),
            tool(
                "ssmcp.exec.wait",
                "Observe this command for at most 55000 ms. Omitted or null wait_ms uses a 55000 ms window; 0 returns an immediate snapshot. A pending receipt keeps the original job_id and leaves the command running. Continue observing that job after the window expires; this does not change its execution timeout.",
                json!({"job_id":{"type":"string"},"wait_ms":{"type":["integer","null"],"minimum":0,"maximum":MAX_READ_WAIT,"default":MAX_READ_WAIT}}),
                &["job_id"],
                true,
            ),
            tool(
                "ssmcp.exec.read",
                "Read incremental stdout/stderr and an atomic status snapshot. Each stream has its own byte cursor; base64 preserves exact bytes. Live streams use bounded tails. Completed pipe streams read their saved capture until retention expires; PTY pages always read their bounded raw-byte buffer without the legacy spill cursor jump. PTY stdout contains merged output and stderr_cursor must stay 0. Artifacts are also accessible through outputs.read.",
                json!({"job_id":{"type":"string"},"stdout_cursor":{"type":"integer","minimum":0,"default":0},
                    "stderr_cursor":{"type":"integer","minimum":0,"default":0},"max_bytes":{"type":"integer","minimum":1,"maximum":32768,"default":16384},
                    "wait_ms":{"type":"integer","minimum":0,"maximum":MAX_READ_WAIT,"default":0}}),
                &["job_id"],
                true,
            ),
            tool(
                "ssmcp.exec.write",
                "Write UTF-8 data or base64 bytes to a pipe or Linux PTY job. PTYs reject close_stdin before writing any bytes. Returns exact written byte count; retry only the remaining bytes after a timeout. close_stdin sends EOF only after all supplied bytes are written. Writes are serialized per job; cancellation and deadlines interrupt blocked writers.",
                json!({"job_id":{"type":"string","minLength":1,"maxLength":128},
                    "data":{"type":"string","maxLength":MAX_INPUT},
                    "data_base64":{"type":"string","maxLength":MAX_INPUT.div_ceil(3)*4},
                    "close_stdin":{"type":"boolean","default":false},
                    "wait_ms":{"type":"integer","minimum":0,"maximum":MAX_INPUT_WAIT,"default":MAX_INPUT_WAIT}}),
                &["job_id"],
                false,
            ),
            tool(
                "ssmcp.exec.resize",
                "Resize a running PTY job, updating its native terminal dimensions and foreground SIGWINCH on Unix.",
                json!({"job_id":{"type":"string","minLength":1,"maxLength":128},
                    "rows":{"type":"integer","minimum":1,"maximum":1000},
                    "cols":{"type":"integer","minimum":1,"maximum":1000}}),
                &["job_id", "rows", "cols"],
                false,
            ),
            tool(
                "ssmcp.exec.cancel",
                "Terminate a job and its owned process tree; return its final state. Safe to repeat for a completed job.",
                id.clone(),
                &["job_id"],
                false,
            ),
            tool(
                "ssmcp.exec.forget",
                "Remove a completed job from the list. Running jobs must be cancelled first; output artifacts retain their normal cleanup policy.",
                id,
                &["job_id"],
                false,
            ),
            tool(
                "ssmcp.exec.events",
                "Read bounded execution events also shown on the client terminal.",
                super::events::schema()["properties"].clone(),
                &[],
                true,
            ),
        ]
    }
    fn list(&self, args: Value) -> Result<Value, String> {
        if !args.is_object() {
            return Err("invalid execution arguments: expected an object".into());
        }
        let has_options = args.as_object().is_some_and(|args| !args.is_empty());
        // Option<T> accepts null, but the advertised optional limit must be an integer.
        if args.get("limit").is_some_and(Value::is_null) {
            return Err(format!("limit must be 1..={MAX_RETAINED}"));
        }
        let args: ListOptions = parse(args)?;
        if args
            .limit
            .is_some_and(|limit| limit == 0 || limit > MAX_RETAINED)
        {
            return Err(format!("limit must be 1..={MAX_RETAINED}"));
        }
        let mut jobs: Vec<_> = self.registry().jobs.values().cloned().collect();
        if args.limit.is_some() {
            jobs.sort_unstable_by(|a, b| {
                b.timing
                    .started
                    .cmp(&a.timing.started)
                    .then_with(|| a.id.cmp(&b.id))
            });
        } else {
            jobs.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        }
        let mut values = Vec::new();
        let mut matched = 0;
        for job in jobs {
            let state = job.state();
            if args.running_only && !state.running {
                continue;
            }
            matched += 1;
            if args.limit.is_some_and(|limit| values.len() >= limit) {
                continue;
            }
            // Filtering and projection share one state lock. Unselected jobs never
            // copy argv, and compact records never construct a full snapshot.
            values.push(if args.compact {
                job.summary_locked(&state)
            } else {
                job.snapshot_locked(&state)
            });
        }
        let returned = values.len();
        let mut result = json!({"jobs":values,"max_running":MAX_JOBS,"max_retained":MAX_RETAINED});
        if has_options {
            result["matched"] = json!(matched);
            result["returned"] = json!(returned);
            result["has_more"] = json!(matched > returned);
        }
        Ok(result)
    }

    pub(crate) fn overview_jobs(&self) -> Value {
        let mut jobs: Vec<_> = self.registry().jobs.values().cloned().collect();
        let retained = jobs.len();
        let running = jobs
            .iter()
            .filter(|job| job.id != "main" && job.state().running)
            .count();
        jobs.sort_unstable_by_key(|job| std::cmp::Reverse(job.timing.started));
        let now = Instant::now();
        let rows=jobs.into_iter().take(32).map(|job| {
            let state=job.state();
            let status=if state.running {"running"} else if state.cancelled {"cancelled"}
                else if state.timed_out {"timed_out"} else if state.error.is_some() || state.exit_signal.is_some()
                    || state.exit_code.is_some_and(|code|code!=0) {"failed"}
                else if state.exit_code==Some(0) {"completed"} else {"unknown"};
            json!({"job_id":job.id,"pid":job.pid,"pid_role":PID_ROLE,"state":status,
                "running":state.running,"exit_code":state.exit_code,"exit_signal":state.exit_signal,
                "cancelled":state.cancelled,"timed_out":state.timed_out,
                "duration_ms":job.timing.elapsed_ms(state.finished.unwrap_or(now).into_std()).to_string(),
                "mode":if job.terminal.is_some(){"pty"}else{"pipes"},
                "scope":if job.creator.call.is_some(){"remote"}else{"local"},
                "infrastructure":job.id=="main",
                "cpu_us":state.usage.map(|usage|usage.cpu_us.to_string()),
                "peak_rss_bytes":state.usage.map(|usage|usage.peak_rss_bytes.to_string()),
                "output_omitted":true})
        }).collect::<Vec<_>>();
        json!({"jobs":rows,"retained":retained,"running_commands":running,
            "limit":32,"has_more":retained>32,"argv_omitted":true,"output_omitted":true,
            "artifact_paths_omitted":true,"measurements":"native_completed_job_usage_when_available"})
    }

    pub async fn call(&self, name: &str, args: Value) -> Result<Value, String> {
        self.call_scoped(name, args, crate::runtime::call_scope::Source::capture())
            .await
    }

    /// Only the native host's validated Exec route supplies a creator. The
    /// retained job, rather than a later result payload, owns that identity.
    pub(crate) async fn call_scoped(
        &self,
        name: &str,
        args: Value,
        creator: crate::runtime::call_scope::Source,
    ) -> Result<Value, String> {
        if name.starts_with("terminal.") {
            return self.terminal_call(name, args, creator).await;
        }
        match name {
            "ssmcp.exec.start" => self.start(args, creator).await,
            "ssmcp.exec.write" => self.write_input(args).await,
            "ssmcp.exec.list" => self.list(args),
            "ssmcp.exec.status" => {
                let args: Id = parse(args)?;
                self.job(&args.job_id)?.result_snapshot(creator).await
            }
            "ssmcp.exec.wait" => {
                let args: Wait = parse(args)?;
                let deadline = args.deadline()?;
                let job = self.job(&args.job_id)?;
                wait_finished(&job, Some(deadline)).await;
                let mut result = job.snapshot();
                let pending = result["running"] == true;
                result["wait_timed_out"] = json!(pending);
                result["wait_status"] = json!(if pending { "pending" } else { "ready" });
                Ok(result)
            }
            "ssmcp.exec.read" => {
                let args: Read = parse(args)?;
                check_wait(args.wait_ms)?;
                if !(1..=32768).contains(&args.max_bytes) {
                    return Err("max_bytes must be 1..=32768".into());
                }
                let job = self.job(&args.job_id)?;
                if let Some(terminal) = &job.terminal {
                    if args.stderr_cursor != 0 {
                        return Err(
                            "PTY stderr is merged into stdout; stderr_cursor must be 0".into()
                        );
                    }
                    let page = terminal
                        .read_page(args.stdout_cursor, args.max_bytes, args.wait_ms)
                        .await?;
                    let snapshot = job.snapshot();
                    return Ok(
                        json!({"job_id":job.id,"running":snapshot["running"],"exit_code":snapshot["exit_code"],
                        "stdout":page["text"],"stdout_base64":page["data_base64"],
                        "stdout_cursor":page["next_cursor"],"stdout_truncated":page["truncated"],
                        "stdout_eof":page["output_eof"] == true && page["next_cursor"] == snapshot["stdout"]["next_cursor"],
                        "stderr":"","stderr_base64":"","stderr_cursor":0,"stderr_truncated":false,"stderr_eof":true,
                        "snapshot":snapshot}),
                    );
                }
                wait_output(&job, args.stdout_cursor, args.stderr_cursor, args.wait_ms).await?;
                // Live and archived output are both bounded memory reads. Keep
                // bytes, cursors, and status in one snapshot without a worker hop.
                let result = {
                    let state = job.state();
                    let (out, on, ot) = state.stdout.read(args.stdout_cursor, args.max_bytes)?;
                    let (err, en, et) = state.stderr.read(args.stderr_cursor, args.max_bytes)?;
                    json!({"job_id":job.id,"snapshot":job.snapshot_locked(&state),"running":state.running,
                        "exit_code":state.exit_code,"stdout":String::from_utf8_lossy(&out),"stderr":String::from_utf8_lossy(&err),
                        "stdout_base64":STANDARD.encode(&out),"stderr_base64":STANDARD.encode(&err),
                        "stdout_cursor":on,"stderr_cursor":en,"stdout_truncated":ot,"stderr_truncated":et,
                        "stdout_eof":state.stdout.eof && on==state.stdout.end,"stderr_eof":state.stderr.eof && en==state.stderr.end})
                };
                // Task artifact sampling performs filesystem I/O. Its ownership
                // check and blocking isolation are independent of output storage.
                #[cfg(target_os = "linux")]
                if job.artifacts.is_some() && same_artifact_owner(&job.creator, &creator) {
                    return tokio::task::spawn_blocking(move || {
                        let mut result = result;
                        job.add_artifact_result(&mut result["snapshot"], &creator);
                        result
                    })
                    .await
                    .map_err(|error| format!("could not read command output: {error}"));
                }
                Ok(result)
            }
            "ssmcp.exec.resize" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Resize {
                    job_id: String,
                    rows: u16,
                    cols: u16,
                }
                let args: Resize = parse(args)?;
                let job = self.job(&args.job_id)?;
                let terminal = job.terminal.as_ref().ok_or("job is not a PTY")?;
                let mut result = terminal
                    .perform(Operation::Resize {
                        rows: args.rows,
                        cols: args.cols,
                    })
                    .await?;
                result["job_id"] = json!(job.id);
                Ok(result)
            }
            "ssmcp.exec.cancel" => {
                let args: Id = parse(args)?;
                protect_main(&args.job_id)?;
                let job = self.job(&args.job_id)?;
                if job.state().running {
                    job.cancel.send_replace(true);
                }
                wait_finished(&job, Some(Instant::now() + Duration::from_secs(8))).await;
                Ok(job.snapshot())
            }
            "ssmcp.exec.forget" => {
                let args: Id = parse(args)?;
                protect_main(&args.job_id)?;
                let forgotten = {
                    let mut registry = self.registry();
                    if registry.closed {
                        return Err("shell command manager is closed".into());
                    }
                    if registry
                        .jobs
                        .get(&args.job_id)
                        .is_some_and(|job| job.state().running)
                    {
                        return Err("job is running; cancel it before forgetting".into());
                    }
                    registry.forget(&args.job_id)
                };
                #[cfg(target_os = "linux")]
                if forgotten {
                    self.reclaim_released_workspaces().await;
                }
                Ok(json!({"job_id":args.job_id,"forgotten":forgotten}))
            }
            "ssmcp.exec.events" => self.events.read(args).await,
            _ => Err(format!("unknown shell execution capability: {name}")),
        }
    }
    fn job(&self, id: &str) -> Result<Arc<Job>, String> {
        if id.is_empty() || id.len() > 128 {
            return Err("invalid job_id".into());
        }
        let registry = self.registry();
        if registry.closed {
            return Err("shell command manager is closed".into());
        }
        registry
            .jobs
            .get(id)
            .cloned()
            .ok_or_else(|| "unknown or expired background job; use exec.list(clientId)".into())
    }
    async fn write_input(&self, args: Value) -> Result<Value, String> {
        let args: Input = parse(args)?;
        if args.wait_ms > MAX_INPUT_WAIT {
            return Err(format!("stdin wait_ms must be 0..={MAX_INPUT_WAIT}"));
        }
        let data = match (args.data, args.data_base64) {
            (Some(_), Some(_)) => return Err("provide data or data_base64, not both".into()),
            (Some(data), None) => data.into_bytes(),
            (None, Some(data)) => {
                if data.len() > MAX_INPUT.div_ceil(3) * 4 {
                    return Err(format!("stdin is limited to {MAX_INPUT} bytes per write"));
                }
                STANDARD
                    .decode(data)
                    .map_err(|error| format!("invalid stdin base64: {error}"))?
            }
            (None, None) if args.close_stdin => Vec::new(),
            (None, None) => return Err("provide data, data_base64 or close_stdin:true".into()),
        };
        if data.len() > MAX_INPUT {
            return Err(format!("stdin is limited to {MAX_INPUT} bytes per write"));
        }
        let job = self.job(&args.job_id)?;
        if let Some(terminal) = &job.terminal {
            if args.close_stdin {
                return Err("close_stdin is not supported for a PTY; no input was written".into());
            }
            let (written, timed_out, error) = terminal.write_counted(&data, args.wait_ms).await;
            let result = job.write_result(written, data.len(), timed_out, error);
            self.events.push_scoped(
                json!({"type":"exec.stdin","job_id":job.id,
                "written":written,"closed":result["closed"],"timed_out":timed_out}),
                job.creator.clone(),
            );
            return Ok(result);
        }
        if job.input_mode != InputMode::Pipe {
            return Err("stdin is disabled; start the job with stdin:'pipe'".into());
        }
        let mut stopped = job.input_stopped.subscribe();
        if *stopped.borrow() {
            return if data.is_empty() && args.close_stdin {
                Ok(job.write_result(0, 0, false, None))
            } else {
                Err("job stdin is closed".into())
            };
        }
        let deadline = std::time::Instant::now() + Duration::from_millis(args.wait_ms);
        let mut input = tokio::select! {
            biased;
            _ = stopped.changed() => return Ok(job.write_result(0,data.len(),false,Some("job stdin closed before the write".into()))),
            result = command_timeout(deadline, job.stdin.lock()) => match result {
                Ok(input) => input,
                Err(DeadlineError::Elapsed) => return Ok(job.write_result(0,data.len(),true,None)),
                #[cfg(unix)]
                Err(DeadlineError::Reactor(error)) => return Err(error.to_string()),
            }
        };
        let mut written = 0;
        let mut timed_out = false;
        let mut error = None;
        while written < data.len() {
            if *stopped.borrow() {
                error = Some("job stdin closed during the write".into());
                break;
            }
            let Some(pipe) = input.as_mut() else {
                error = Some("job stdin is closed".into());
                break;
            };
            // One write is cancellation-safe. write_all would hide partially
            // accepted bytes when a deadline or command exit interrupts it.
            let result = tokio::select! {
                biased;
                _ = stopped.changed() => {
                    error = Some("job stdin closed during the write".into());
                    break;
                },
                result = command_timeout(deadline, pipe.write(&data[written..])) => result,
            };
            match result {
                Ok(Ok(0)) => {
                    error = Some("job stdin accepted zero bytes".into());
                    break;
                }
                Ok(Ok(count)) => {
                    written += count;
                    job.state().stdin_written += count as u64;
                }
                Ok(Err(cause)) => {
                    error = Some(format!("stdin write failed: {cause}"));
                    break;
                }
                #[cfg(unix)]
                Err(DeadlineError::Reactor(cause)) => {
                    error = Some(cause.to_string());
                    break;
                }
                Err(DeadlineError::Elapsed) => {
                    timed_out = true;
                    break;
                }
            }
        }
        if error.is_some() || (written == data.len() && args.close_stdin) {
            input.take();
            job.stop_input();
        }
        drop(input);
        let result = job.write_result(written, data.len(), timed_out, error);
        self.events.push_scoped(
            json!({"type":"exec.stdin","job_id":job.id,
            "written":written,"closed":result["closed"],"timed_out":timed_out}),
            job.creator.clone(),
        );
        Ok(result)
    }

    async fn start(
        &self,
        args: Value,
        creator: crate::runtime::call_scope::Source,
    ) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct ReuseOptions {
            input_version: String,
            #[serde(default)]
            ttl_ms: u64,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Start {
            command: Vec<String>,
            reuse: Option<ReuseOptions>,
            title: Option<String>,
            cwd: Option<PathBuf>,
            env: Option<HashMap<String, String>>,
            artifact_budget_bytes: Option<u64>,
            #[serde(default)]
            track_artifacts: bool,
            #[serde(default)]
            temporary_artifacts: bool,
            #[serde(default)]
            managed_workspace: bool,
            stdin: Option<InputMode>,
            mode: Option<Mode>,
            rows: Option<u16>,
            cols: Option<u16>,
            #[serde(default)]
            timeout_ms: u64,
        }
        let args: Start = parse(args)?;
        if args.managed_workspace && args.cwd.is_some() {
            return Err("managed_workspace chooses its own task directory; omit cwd".into());
        }
        let temporary_artifacts = args.temporary_artifacts || args.managed_workspace;
        let stdin = args.stdin.unwrap_or_default();
        if args.mode == Some(Mode::Pty) {
            if !cfg!(target_os = "linux") {
                return Err("explicit exec PTY mode requires Linux exact-count input; native portable terminals remain available through terminal.open".into());
            }
            if args.stdin.is_some() {
                return Err("PTY mode owns stdin; omit the pipe/null stdin option".into());
            }
            if args.artifact_budget_bytes.is_some() || args.track_artifacts || temporary_artifacts {
                return Err("task artifact supervision currently requires pipes mode".into());
            }
            if args.rows.is_some_and(|n| n == 0 || n > 1000)
                || args.cols.is_some_and(|n| n == 0 || n > 1000)
            {
                return Err("PTY rows and cols must be 1..=1000".into());
            }
        } else if args.rows.is_some() || args.cols.is_some() {
            return Err("rows and cols require mode:'pty'".into());
        }
        let title = job_title(args.title)?;
        let artifact_budget = args.artifact_budget_bytes.or_else(|| {
            (args.track_artifacts || temporary_artifacts).then_some(DEFAULT_ARTIFACT_BUDGET_BYTES)
        });
        if let Some(budget) = artifact_budget {
            if budget == 0 {
                return Err("artifact_budget_bytes must be positive".into());
            }
            if !cfg!(target_os = "linux") {
                return Err("task artifact budgets are available on Linux".into());
            }
            if (temporary_artifacts || !creator.allows_local_artifact_tracking())
                && creator
                    .call
                    .as_ref()
                    .and_then(|scope| scope.thread())
                    .is_none()
            {
                return Err("task artifact budgets require a verified Agent thread".into());
            }
        }
        if args.command.is_empty()
            || args.command.len() > MAX_COMMAND_ARGS
            || args.command[0].is_empty()
            || args
                .command
                .iter()
                .any(|s| s.len() > 8192 || s.contains('\0'))
            || args.command.iter().map(String::len).sum::<usize>() > 65536
        {
            return Err("command must contain 1..=256 argv strings, at most 8192 bytes each and 65536 bytes total".into());
        }
        if let Some(env) = &args.env
            && (env.len() > 128
                || env.iter().any(|(k, v)| {
                    k.is_empty()
                        || k.len() > 128
                        || k.contains(['=', '\0'])
                        || v.len() > 8192
                        || v.contains('\0')
                })
                || env.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>() > 65536)
        {
            return Err("invalid or oversized environment override".into());
        }
        let requested = args.cwd.unwrap_or_else(|| self.cwd());
        let cwd = if requested.is_absolute() {
            requested
        } else {
            self.root.join(requested)
        }
        .canonicalize()
        .map_err(|error| format!("invalid execution cwd: {error}"))?;
        if !cwd.is_dir() || !cwd.starts_with(&self.root) {
            return Err("cwd must be an existing directory inside the authorized workspace".into());
        }
        // Resolve the execution semantics and caller identity before sharing a job.
        let reservation = if let Some(options) = &args.reuse {
            if args.mode == Some(Mode::Pty)
                || (args.mode.is_none() && self.observer.is_some())
                || stdin != InputMode::Null
                || artifact_budget.is_some()
            {
                return Err("exec reuse requires untracked pipes with null stdin; use mode:'pipes' when terminal observation is enabled".into());
            }
            if options.input_version.trim().is_empty() || options.input_version.len() > 128 {
                return Err(
                    "reuse.input_version must be nonblank and at most 128 UTF-8 bytes".into(),
                );
            }
            let key = reuse::Key::new(
                &creator,
                &cwd,
                &args.command,
                args.env.as_ref(),
                args.timeout_ms,
                title.as_deref(),
                &options.input_version,
            )?;
            let ttl = Duration::from_millis(options.ttl_ms);
            let decision = self.reuse.acquire(key, ttl, |id| self.job(id).ok()).await?;
            match decision {
                reuse::Decision::Start(reservation) => Some(reservation),
                reuse::Decision::Joined(job) => return Ok(reuse_receipt(&job, "joined")),
                reuse::Decision::Cached(job) => return Ok(reuse_receipt(&job, "cached")),
            }
        } else {
            None
        };
        if args.mode == Some(Mode::Pty) {
            let id = self.next_job_id();
            let live = self
                .interactive_shell
                .lock()
                .unwrap()
                .as_ref()
                .is_none_or(|shell| shell.live);
            if let Some(pool) = &self.observer {
                pool.terminal_begin(&id, &cwd).await?;
            }
            let started = self.spawn_pty(
                PtyStart {
                    id: id.clone(),
                    command: args.command,
                    title,
                    cwd,
                    env: args.env.unwrap_or_default(),
                    timeout_ms: args.timeout_ms,
                    size: Some((args.rows.unwrap_or(24), args.cols.unwrap_or(80))),
                    live,
                    compatibility_limit: false,
                },
                creator,
            );
            if started.is_err()
                && let Some(pool) = &self.observer
            {
                pool.terminal_closed(&id);
            }
            let job = started?;
            return Ok(job.snapshot());
        }
        let store = &self.output;
        // Reserve capacity before spawning: rejected requests must never run commands.
        let permit = self.slots.clone().try_acquire_owned().map_err(|_| {
            format!("at most {MAX_JOBS} commands may run at once; wait or cancel an existing job")
        })?;
        let id = format!(
            "{}-{:x}",
            self.namespace,
            NEXT_JOB.fetch_add(1, Ordering::Relaxed)
        );
        #[cfg(target_os = "linux")]
        let mut artifacts = artifact_budget
            .map(|limit| artifacts::Artifacts::new(&self.root, limit, temporary_artifacts))
            .transpose()
            .map_err(|err| format!("could not prepare task artifact directory: {err}"))?;
        #[cfg(target_os = "linux")]
        let cwd = if args.managed_workspace {
            artifacts
                .as_ref()
                .expect("managed workspace allocated")
                .path
                .clone()
        } else {
            cwd
        };
        let observation = match &self.observer {
            Some(pool) => Some(pool.begin(id.clone(), &json!(args.command), &cwd).await?),
            None => None,
        };
        let tty_slot = observation.as_ref().map(crate::observer::Lease::slot_id);
        let mut registry = self.registry();
        if registry.closed {
            return Err("shell command manager is closed".into());
        }
        let evicted = if registry.jobs.len() >= MAX_RETAINED {
            registry
                .jobs
                .values()
                .filter(|job| job.id != "main" && !job.state().running)
                .min_by_key(|job| job.timing.started)
                .map(|job| job.id.clone())
        } else {
            None
        };
        let mut command = Command::new(&args.command[0]);
        command
            .args(&args.command[1..])
            .current_dir(&cwd)
            .stdin(if stdin == InputMode::Pipe {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        let pty_reader = if args.mode.is_none()
            && let Some(lease) = &observation
        {
            let (reader, stdout, stderr) = crate::observer::pty::Output::open(lease)
                .map_err(|error| format!("could not open command PTY: {error}"))?;
            command
                .stdout(stdout)
                .stderr(stderr)
                .env("TERM", "xterm-256color");
            Some(reader)
        } else {
            None
        };
        #[cfg(unix)]
        let output_mode = if pty_reader.is_some() { "pty" } else { "pipes" };
        #[cfg(windows)]
        let output_mode = "pipes";
        if let Some(env) = args.env {
            command.envs(env);
        }
        let started = std::time::Instant::now();
        let deadline = (args.timeout_ms != 0)
            .then(|| {
                started
                    .checked_add(Duration::from_millis(args.timeout_ms))
                    .ok_or("timeout_ms cannot be represented by the execution clock")
            })
            .transpose()?;
        let timing = ExecutionTiming { started, deadline };
        #[cfg(target_os = "linux")]
        if let Some(artifacts) = &artifacts {
            command
                .env("TMPDIR", &artifacts.path)
                .env("SSMCP_ARTIFACT_DIR", &artifacts.path);
            if args.managed_workspace {
                command.env("SSMCP_PROJECT_ROOT", &self.root);
            }
        }
        #[cfg(target_os = "linux")]
        let mut memory = super::command_memory::CommandMemory::for_job()
            .map_err(|error| format!("could not enforce command memory ceiling: {error}"))?;
        #[cfg(target_os = "linux")]
        let process =
            ExecManaged::spawn_limited(&mut command, creator.call.is_none(), memory.as_ref());
        #[cfg(not(target_os = "linux"))]
        let process = ExecManaged::spawn(&mut command);
        let mut process = process.map_err(|e| format!("could not start command: {e}"))?;
        #[cfg(target_os = "linux")]
        if let Some(artifacts) = &mut artifacts {
            artifacts.mark_started();
        }
        #[cfg(unix)]
        let (pid, stdin_pipe, stdout, stderr) = {
            let child = &mut process.child;
            let (stdout, stderr) = if let Some(reader) = pty_reader {
                (CommandOutput::Pty(reader), CommandOutput::Empty)
            } else {
                (
                    CommandOutput::Stdout(
                        child
                            .take_stdout()
                            .map_err(|error| format!("could not register stdout: {error}"))?
                            .ok_or("command stdout unavailable")?,
                    ),
                    CommandOutput::Stderr(
                        child
                            .take_stderr()
                            .map_err(|error| format!("could not register stderr: {error}"))?
                            .ok_or("command stderr unavailable")?,
                    ),
                )
            };
            let stdin_pipe = child
                .take_stdin()
                .map_err(|error| format!("could not register stdin: {error}"))?;
            (child.id(), stdin_pipe, stdout, stderr)
        };
        #[cfg(windows)]
        let (pid, stdin_pipe, stdout, stderr) = {
            let child = &mut process.child;
            let pid = child.id().ok_or("command has no process ID")?;
            let stdout: CommandOutput =
                Box::new(child.stdout.take().ok_or("command stdout unavailable")?);
            let stderr: CommandOutput =
                Box::new(child.stderr.take().ok_or("command stderr unavailable")?);
            (pid, child.stdin.take(), stdout, stderr)
        };
        let (cancel, cancel_rx) = watch::channel(false);
        let (input_stopped, _) = watch::channel(stdin != InputMode::Pipe);
        let job = Arc::new(Job {
            creator,
            id: id.clone(),
            pid,
            command: args.command,
            title,
            cwd,
            timing,
            state: Mutex::new(State {
                usage: None,
                #[cfg(target_os = "linux")]
                memory: memory
                    .as_ref()
                    .map_or_else(Default::default, |m| m.initial_receipt()),
                running: true,
                #[cfg(target_os = "linux")]
                tree_reaped: false,
                exit_code: None,
                exit_signal: None,
                cancelled: false,
                timed_out: false,
                error: None,
                finished: None,
                stdin_open: stdin == InputMode::Pipe,
                stdin_written: 0,
                stdout: Output::new(store, format!("job:{id}:stdout")),
                stderr: Output::new(store, format!("job:{id}:stderr")),
            }),
            output_changed: Arc::new(Notify::new()),
            completed: Arc::new(Notify::new()),
            cancel,
            input_mode: stdin,
            stdin: AsyncMutex::new(stdin_pipe),
            input_stopped,
            observation: Mutex::new(observation),
            output_mode,
            tty_slot,
            terminal: None,
            #[cfg(target_os = "linux")]
            artifacts: artifacts.map(Mutex::new),
            #[cfg(target_os = "linux")]
            temporary_artifacts,
        });
        let (ready, start) = command_ready::channel::<Option<crate::worker::NativeCommandLog>>();
        let events = self.events.clone();
        let worker = job.clone();
        command_task(async move {
            let Ok(worker_command) = start.await else {
                return;
            };
            let out = command_task(capture(worker.clone(), stdout, "stdout", events.clone()));
            let err = command_task(capture(worker.clone(), stderr, "stderr", events.clone()));
            let exit = async {
                process
                    .wait()
                    .await
                    .map(|status| (status.code(), exit_signal(&status)))
            };
            let observe = completion::observe(exit, cancel_rx, worker.timing.deadline);
            #[cfg(target_os = "linux")]
            let outcome = match memory.as_mut() {
                Some(m) => m.observe(observe).await,
                None => observe.await,
            };
            #[cfg(not(target_os = "linux"))]
            let outcome = observe.await;
            // Wake blocked/queued writers before waiting for their pipe lock.
            // Command cancellation and execution deadlines must not wait for
            // a reader that has stopped consuming stdin.
            worker.stop_input();
            worker.stdin.lock().await.take();
            process.shutdown().await;
            #[cfg(target_os = "linux")]
            let memory = match memory {
                Some(m) => m.finish().await,
                None => Default::default(),
            };
            #[cfg(target_os = "linux")]
            let usage = process.take_usage();
            tokio::join!(drain(out, &worker, "stdout"), drain(err, &worker, "stderr"));
            #[cfg(target_os = "linux")]
            if worker.temporary_artifacts
                && outcome.code == Some(0)
                && let Some(artifacts) = &worker.artifacts
                && let Ok(mut artifacts) = artifacts.try_lock()
            {
                artifacts.seal();
            }

            {
                let mut state = worker.state();
                // Status reads can observe completion without a notification.
                // Release capacity before publishing it under the same lock.
                drop(permit);
                state.running = false;
                // The Linux supervisor can report a normal zero exit only
                // after reaping the complete owned tree. A signal or other
                // status cannot exclude supervisor escalation/failure.
                #[cfg(target_os = "linux")]
                {
                    state.tree_reaped = outcome.code == Some(0);
                    state.usage = usage;
                    state.memory = memory;
                }
                state.exit_code = outcome.code;
                state.cancelled = outcome.cancelled;
                state.timed_out = outcome.timed_out;
                state.error = outcome.error;
                state.exit_signal = outcome.signal;
                state.finished = Some(Instant::now());
            }
            let status = {
                let state = worker.state();
                if state.cancelled {
                    "cancelled".into()
                } else if state.timed_out {
                    "timed out".into()
                } else if let Some(error) = &state.error {
                    format!("failed: {error}")
                } else if let Some(code) = state.exit_code {
                    format!("exit {code}")
                } else if let Some(signal) = state.exit_signal {
                    format!("signal {signal}")
                } else {
                    "finished without a reported exit status".into()
                }
            };
            if let Some(command) = worker_command {
                command.finish(&status);
            }
            if let Some(lease) = worker.observation.lock().unwrap().take() {
                lease.finish(&status);
            }
            let mut snapshot = worker.snapshot();
            snapshot["type"] = json!("exec.exited");
            worker.creator.report_task_failure(&snapshot);
            events.push_scoped(snapshot, worker.creator.clone());
            let output_changed = worker.output_changed.clone();
            let completed = worker.completed.clone();
            drop(worker);
            output_changed.notify_waiters();
            completed.notify_waiters();
        })
        .map_err(|error| format!("could not supervise command: {error}"))?;
        // A failed spawn must leave the retained history untouched.
        if let Some(id) = &evicted {
            registry.forget(id);
        }
        registry.jobs.insert(id.clone(), job.clone());
        drop(registry);
        let worker_command = crate::worker::native_command_started(
            &job.creator,
            &job.id,
            &job.command,
            job.title.as_deref(),
        );
        let mut started = job.snapshot();
        started["type"] = json!("exec.started");
        self.events
            .push_execution(started, job.creator.clone(), job.timing);
        let _ = ready.send(worker_command);
        let mut result = job.snapshot();
        #[cfg(target_os = "linux")]
        if let Some(artifacts) = &job.artifacts {
            result["artifacts"] = artifacts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .description();
        }
        result["evicted_job_id"] = json!(evicted);
        if let Some(reservation) = reservation {
            reservation.publish(&job.id);
            result["reuse"] = json!({"status":"started"});
        }
        Ok(result)
    }
    pub async fn shutdown(&self) {
        let jobs: Vec<_> = {
            let mut registry = self.registry();
            if registry.closed {
                return;
            }
            registry.closed = true;
            registry.jobs.values().cloned().collect()
        };
        for job in &jobs {
            job.cancel.send_replace(true);
            if job.terminal.is_some() {
                crate::client::terminal::close_session(&job.id);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        let waits = jobs.iter().map(|job| wait_finished(job, Some(deadline)));
        futures_util::future::join_all(waits).await;
        drop(jobs);
        #[cfg(target_os = "linux")]
        self.reclaim_temporary().await;
        self.events.close();
    }

    #[cfg(target_os = "linux")]
    async fn reclaim_temporary(&self) {
        {
            let mut registry = self.registry();
            let jobs = registry
                .jobs
                .drain()
                .map(|(_, job)| job)
                .filter(|job| job.temporary_artifacts)
                .collect::<Vec<_>>();
            registry.retired_temporary.extend(jobs);
        }
        self.reclaim_released_workspaces().await;
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn reclaim_released_workspaces(&self) {
        if self.registry().retired_temporary.is_empty() {
            return;
        }
        let root = self.root.clone();
        let safety = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
            let config = crate::managed_files::config(&root)?;
            if !config.enabled {
                return Ok(None);
            }
            let worktrees = artifacts::registered_worktrees(
                &root,
                std::time::Instant::now() + artifacts::CLEANUP_TIME,
            )?;
            Ok(Some((config, worktrees)))
        })
        .await;
        let (config, worktrees) = match safety {
            Ok(Ok(Some(facts))) => facts,
            Ok(Ok(None)) => return,
            Ok(Err(error)) => {
                eprintln!(
                    "ssmcp: preserving released task workspaces because cleanup eligibility could not be verified: {error}"
                );
                return;
            }
            Err(_) => return,
        };
        let mut jobs = VecDeque::new();
        {
            let mut registry = self.registry();
            registry.retired_temporary.retain(|job| {
                if Arc::strong_count(job) != 1 || !job.state().tree_reaped {
                    return true;
                }
                let Some(finished) = job.state().finished else {
                    return true;
                };
                let Some(artifacts) = &job.artifacts else {
                    return true;
                };
                let Ok(tracked) = artifacts.try_lock() else {
                    return true;
                };
                if worktrees.iter().any(|path| {
                    path.starts_with(&tracked.path)
                        || (tracked.path.starts_with(path) && !self.root.starts_with(path))
                }) {
                    return true;
                }
                if !config.released_job_eligible(
                    tracked.relative_directory(),
                    finished.elapsed().as_secs(),
                ) {
                    return true;
                }
                jobs.push_back(job.clone());
                false
            });
        }
        if jobs.is_empty() {
            return;
        }
        let deadline = std::time::Instant::now() + artifacts::CLEANUP_TIME;
        let (done, result) = tokio::sync::oneshot::channel();
        // The async runtime may be about to shut down. A stuck filesystem
        // syscall cannot hold the runtime or extend its async wait.
        let thread = std::thread::Builder::new().name("ssmcp-artifact-reclaim".into()).spawn(move || {
            for job in jobs {
                let job = match Arc::try_unwrap(job) {
                    Ok(job) => job,
                    Err(job) => {
                        eprintln!("ssmcp: preserving temporary artifacts for job {} (active job references)", job.id);
                        continue;
                    }
                };
                if !job.state().tree_reaped {
                    eprintln!("ssmcp: preserving temporary artifacts for job {} (owned tree exit unverified)", job.id);
                    continue;
                }
                if let Some(artifacts) = job.artifacts {
                    artifacts.into_inner().unwrap_or_else(|e| e.into_inner()).reclaim(deadline);
                }
            }
            let _ = done.send(());
        });
        match thread {
            Err(error) => {
                eprintln!("ssmcp: could not start temporary artifact reclamation: {error}")
            }
            Ok(_) => match timeout_at(deadline.into(), result).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => {
                    eprintln!("ssmcp: temporary artifact reclamation stopped unexpectedly")
                }
                Err(_) => eprintln!("ssmcp: temporary artifact reclamation reached its time limit"),
            },
        }
    }
}

fn protect_main(id: &str) -> Result<(), String> {
    if id == "main" {
        Err("main is the connection terminal; disconnect the client to close it".into())
    } else {
        Ok(())
    }
}

fn valid_terminal_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)
}

fn terminal_id(args: Value) -> Result<String, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Id {
        terminal_id: String,
    }
    let args: Id = parse(args)?;
    if !valid_terminal_id(&args.terminal_id) {
        return Err("invalid terminal_id".into());
    }
    Ok(args.terminal_id)
}

fn interactive_command(shell: &Path) -> Vec<String> {
    let mut command = vec![shell.to_string_lossy().into_owned()];
    #[cfg(unix)]
    command.push("-i".into());
    #[cfg(windows)]
    {
        let name = shell
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(name.as_str(), "bash" | "zsh" | "sh" | "fish") {
            command.push("-i".into());
        }
        if matches!(name.as_str(), "powershell" | "pwsh") {
            command.push("-NoLogo".into());
        }
    }
    command
}

fn exit_signal(status: &std::process::ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let registry = self.registry.get_mut().unwrap_or_else(|e| e.into_inner());
        for job in registry.jobs.values() {
            job.cancel.send_replace(true);
        }
    }
}
fn wait_deadline(ms: u64) -> Result<Instant, String> {
    check_wait(ms)?;
    Instant::now()
        .checked_add(Duration::from_millis(ms))
        .ok_or_else(|| "wait_ms cannot be represented by the execution clock".into())
}

async fn wait_finished(job: &Job, deadline: Option<Instant>) {
    // Register before checking state so an exit between the check and await is observed.
    let notified = job.completed.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if !job.state().running {
        return;
    }
    match deadline {
        Some(deadline) if deadline > Instant::now() => {
            let _ = timeout_at(deadline, notified).await;
        }
        Some(_) => {}
        None => notified.await,
    }
}
async fn wait_output(job: &Job, out: u64, err: u64, wait_ms: u64) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_millis(wait_ms);
    loop {
        let notified = job.output_changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        {
            let state = job.state();
            if out > state.stdout.end || err > state.stderr.end {
                return Err("output cursor is ahead of the stream".into());
            }
            if state.stdout.end > out || state.stderr.end > err || !state.running || wait_ms == 0 {
                return Ok(());
            }
        }
        if timeout_at(deadline, notified).await.is_err() {
            return Ok(());
        }
    }
}
fn command_task<F>(future: F) -> std::io::Result<JoinHandle<F::Output>>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    #[cfg(unix)]
    {
        Driver::get()?.spawn(future)
    }
    #[cfg(windows)]
    {
        Ok(tokio::spawn(future))
    }
}

async fn capture(
    job: Arc<Job>,
    mut reader: CommandOutput,
    stream: &'static str,
    events: Arc<EventLog>,
) {
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) => {
                finish_output(&job, stream, None);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                finish_output(
                    &job,
                    stream,
                    Some(format!("could not read {stream}: {error}")),
                );
                break;
            }
            Ok(count) => {
                if let Some(lease) = job.observation.lock().unwrap().as_ref() {
                    lease.append(&buffer[..count]);
                }
                let (offset, notice) = {
                    let mut state = job.state();
                    let output = if stream == "stdout" {
                        &mut state.stdout
                    } else {
                        &mut state.stderr
                    };
                    let was_spilled = output.capture.is_spilled();
                    let offset = output.end;
                    output.append(&buffer[..count]);
                    (
                        offset,
                        (!was_spilled && output.capture.is_spilled())
                            .then(|| output.capture.metadata()),
                    )
                };
                // Retention and live observation are independent: spilling never
                // stops new output events or repeats bytes already displayed.
                events.push_scoped(json!({"type":format!("exec.{stream}"),"job_id":job.id,
                    "method":"command/exec/outputDelta","params":{"deltaBase64":STANDARD.encode(&buffer[..count]),
                    "stream":stream,"processId":job.id,"offset":offset,"next_offset":offset+count as u64}}), job.creator.clone());
                if let Some(artifact) = notice {
                    events.push_scoped(json!({"type":"ssmcp.output_archived","job_id":job.id,"stream":stream,"artifact":artifact}), job.creator.clone());
                }
                job.output_changed.notify_waiters();
                #[cfg(unix)]
                zrun::yield_now().await;
            }
        }
    }
}
fn finish_output(job: &Job, stream: &str, error: Option<String>) {
    let mut state = job.state();
    let output = if stream == "stdout" {
        &mut state.stdout
    } else {
        &mut state.stderr
    };
    output.finish(error);
    drop(state);
    job.output_changed.notify_waiters();
}
async fn drain(handle: std::io::Result<JoinHandle<()>>, job: &Job, stream: &str) {
    let mut handle = match handle {
        Ok(handle) => handle,
        Err(error) => {
            finish_output(
                job,
                stream,
                Some(format!("could not start {stream} capture: {error}")),
            );
            return;
        }
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    match command_timeout(deadline, &mut handle).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => finish_output(
            job,
            stream,
            Some(format!("{stream} capture task failed: {error}")),
        ),
        Err(error) => {
            handle.abort();
            let _ = handle.await;
            let message = match error {
                DeadlineError::Elapsed => {
                    "output pipe remained open after command exit; capture stopped".into()
                }
                #[cfg(unix)]
                DeadlineError::Reactor(error) => format!("command reactor stopped: {error}"),
            };
            finish_output(job, stream, Some(message));
        }
    }
}

fn tool(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    readonly: bool,
) -> Value {
    json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":readonly,"destructiveHint":!readonly,"openWorldHint":!readonly}})
}
fn parse<T: for<'de> Deserialize<'de>>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("invalid execution arguments: {e}"))
}
fn job_title(title: Option<String>) -> Result<Option<String>, String> {
    title
        .map(|title| {
            if title.chars().count() > MAX_TITLE_CHARS
                || title
                    .chars()
                    .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
                || title.trim().is_empty()
            {
                return Err(format!(
                    "title must contain 1..={MAX_TITLE_CHARS} Unicode characters, with non-whitespace text and no control or line-separator characters"
                ));
            }
            Ok(title.trim().to_owned())
        })
        .transpose()
}
fn empty(args: Value) -> Result<(), String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}
    let _: Empty = parse(args)?;
    Ok(())
}
fn check_wait(ms: u64) -> Result<(), String> {
    if ms > MAX_READ_WAIT {
        Err(format!("wait_ms must be 0..={MAX_READ_WAIT}"))
    } else {
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    job_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListOptions {
    limit: Option<usize>,
    #[serde(default)]
    running_only: bool,
    #[serde(default)]
    compact: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    job_id: String,
    data: Option<String>,
    data_base64: Option<String>,
    #[serde(default)]
    close_stdin: bool,
    #[serde(default = "default_wait")]
    wait_ms: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wait {
    job_id: String,
    wait_ms: Option<u64>,
}
impl Wait {
    fn deadline(&self) -> Result<Instant, String> {
        wait_deadline(self.wait_ms.unwrap_or(MAX_READ_WAIT))
    }
}
fn default_wait() -> u64 {
    5000
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    job_id: String,
    #[serde(default)]
    stdout_cursor: u64,
    #[serde(default)]
    stderr_cursor: u64,
    #[serde(default = "default_bytes")]
    max_bytes: usize,
    #[serde(default)]
    wait_ms: u64,
}
fn default_bytes() -> usize {
    16384
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn isolated_output() -> Arc<OutputStore> {
        OutputStore::new_connection().unwrap()
    }

    fn completed_job(store: &Arc<OutputStore>) -> Arc<Job> {
        let id = format!("test-{}", NEXT_JOB.fetch_add(1, Ordering::Relaxed));
        let (cancel, _) = watch::channel(false);
        let (input_stopped, _) = watch::channel(true);
        let mut stdout = Output::new(store, format!("job:{id}:stdout"));
        let mut stderr = Output::new(store, format!("job:{id}:stderr"));
        stdout.finish(None);
        stderr.finish(None);
        Arc::new(Job {
            creator: crate::runtime::call_scope::Source::default(),
            id,
            pid: 0,
            command: vec!["completed fixture".into()],
            title: None,
            cwd: std::env::current_dir().unwrap(),
            timing: ExecutionTiming::new(Instant::now().into_std(), 0),
            state: Mutex::new(State {
                usage: None,
                #[cfg(target_os = "linux")]
                memory: Default::default(),
                running: false,
                #[cfg(target_os = "linux")]
                tree_reaped: false,
                exit_code: Some(0),
                exit_signal: None,
                cancelled: false,
                timed_out: false,
                error: None,
                finished: Some(Instant::now()),
                stdin_open: false,
                stdin_written: 0,
                stdout,
                stderr,
            }),
            output_changed: Arc::new(Notify::new()),
            completed: Arc::new(Notify::new()),
            cancel,
            input_mode: InputMode::Null,
            stdin: AsyncMutex::new(None),
            input_stopped,
            observation: Mutex::new(None),
            output_mode: "pipes",
            tty_slot: None,
            terminal: None,
            #[cfg(target_os = "linux")]
            artifacts: None,
            #[cfg(target_os = "linux")]
            temporary_artifacts: false,
        })
    }

    #[tokio::test]
    async fn compact_job_list_bounds_long_argv_and_preserves_full_status() {
        let shell = Shell::new();
        let marker = "SSMCP_LIST_LONG_ARGV_MARKER";
        let argument = format!("{marker}{}", "x".repeat(4096 - marker.len()));
        let mut command = vec!["python3".to_owned(), "-c".to_owned(), "pass".to_owned()];
        command.extend((0..8).map(|_| argument.clone()));
        let started = Instant::now().into_std();
        let mut jobs = Vec::new();
        for index in 0..20 {
            let mut job = completed_job(&shell.output);
            let record = Arc::get_mut(&mut job).unwrap();
            record.command = command.clone();
            record.title = Some(format!("恢复 {index:02} {}", "界".repeat(150)));
            record.cwd = PathBuf::from("fixture-workspace");
            record.timing = ExecutionTiming::new(started + Duration::from_nanos(index), 0);
            shell.registry().jobs.insert(job.id.clone(), job.clone());
            jobs.push(job);
        }
        let legacy = shell.call("ssmcp.exec.list", json!({})).await.unwrap();
        assert_eq!(legacy.as_object().unwrap().len(), 3);
        assert_eq!(legacy["jobs"].as_array().unwrap().len(), jobs.len());
        assert_eq!(legacy["max_running"], MAX_JOBS);
        assert_eq!(legacy["max_retained"], MAX_RETAINED);
        assert!(serde_json::to_vec(&legacy).unwrap().len() > 600_000);
        let compact = shell
            .call("ssmcp.exec.list", json!({"limit":3,"compact":true}))
            .await
            .unwrap();
        assert_eq!(compact["matched"], 20);
        assert_eq!(compact["returned"], 3);
        assert_eq!(compact["has_more"], true);
        let encoded = serde_json::to_vec(&compact).unwrap();
        assert!(encoded.len() < 8 * 1024);
        assert!(
            !String::from_utf8(encoded)
                .unwrap()
                .contains("SSMCP_LIST_LONG_ARGV_MARKER")
        );
        for (row, job) in compact["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .zip(jobs.iter().rev())
        {
            assert_eq!(row["job_id"], job.id);
            assert_eq!(row["command_omitted"], true);
            for omitted in ["command", "stdin", "stdout", "stderr"] {
                assert!(row.get(omitted).is_none());
            }
            let full = shell
                .call("ssmcp.exec.status", json!({"job_id":job.id}))
                .await
                .unwrap();
            assert_eq!(full["command"], json!(command));
            for field in [
                "title",
                "cwd",
                "state",
                "running",
                "exit_code",
                "exit_signal",
                "cancelled",
                "timed_out",
                "error",
                "duration_ms",
                "timeout_ms",
                "mode",
                "pid_role",
            ] {
                assert_eq!(row[field], full[field], "{field}");
            }
        }
        // Listing neither consumes output nor changes registry entries or running slots.
        assert_eq!(
            shell.call("ssmcp.exec.list", json!({})).await.unwrap(),
            legacy
        );
        assert_eq!(shell.slots.available_permits(), MAX_JOBS);
    }

    #[tokio::test]
    async fn job_list_limits_by_start_time_and_filters_running_jobs_first() {
        let shell = Shell::new();
        let started = Instant::now().into_std();
        for (id, offset, running) in [
            ("fixture-e", 0, true),
            ("fixture-f", 1, true),
            ("fixture-10", 2, false),
        ] {
            let mut job = completed_job(&shell.output);
            let record = Arc::get_mut(&mut job).unwrap();
            record.id = id.into();
            record.timing = ExecutionTiming::new(started + Duration::from_nanos(offset), 0);
            if running {
                let state = record.state.get_mut().unwrap();
                state.running = true;
                state.exit_code = None;
                state.finished = None;
            }
            shell.registry().jobs.insert(job.id.clone(), job);
        }
        let legacy = shell.call("ssmcp.exec.list", json!({})).await.unwrap();
        let ids: Vec<_> = legacy["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["job_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["fixture-10", "fixture-e", "fixture-f"]);
        let latest = shell
            .call("ssmcp.exec.list", json!({"limit":1}))
            .await
            .unwrap();
        assert_eq!(latest["jobs"][0]["job_id"], "fixture-10");
        assert!(latest["jobs"][0]["command"].is_array());
        assert_eq!(latest["matched"], 3);
        assert_eq!(latest["has_more"], true);
        let running = shell
            .call(
                "ssmcp.exec.list",
                json!({"limit":1,"running_only":true,"compact":true}),
            )
            .await
            .unwrap();
        assert_eq!(running["jobs"][0]["job_id"], "fixture-f");
        assert_eq!(running["jobs"][0]["state"], "running");
        assert_eq!(running["jobs"][0]["running"], true);
        assert!(running["jobs"][0]["exit_code"].is_null());
        assert_eq!(running["matched"], 2);
        assert_eq!(running["returned"], 1);
        assert_eq!(running["has_more"], true);
        let all_running = shell
            .call(
                "ssmcp.exec.list",
                json!({"running_only":true,"compact":true}),
            )
            .await
            .unwrap();
        assert_eq!(all_running["matched"], 2);
        assert_eq!(all_running["returned"], 2);
        assert_eq!(all_running["has_more"], false);
        assert_eq!(shell.registry().jobs.len(), 3);
        assert_eq!(shell.slots.available_permits(), MAX_JOBS);
    }

    #[tokio::test]
    async fn compact_job_list_preserves_exit_evidence_and_unknown_results() {
        let shell = Shell::new();
        let job = completed_job(&shell.output);
        shell.registry().jobs.insert(job.id.clone(), job.clone());
        let duration = job.snapshot()["duration_ms"].clone();
        for (code, signal, error, cancelled, timed_out, expected) in [
            (None, None, None, false, false, "unknown"),
            (Some(0), None, None, false, false, "completed"),
            (Some(7), None, None, false, false, "completed"),
            (None, Some(15), None, false, false, "completed"),
            (None, None, Some("wait failed"), false, false, "failed"),
            (None, None, None, true, false, "cancelled"),
            (None, None, None, false, true, "timed_out"),
        ] {
            {
                let mut state = job.state();
                state.exit_code = code;
                state.exit_signal = signal;
                state.error = error.map(str::to_owned);
                state.cancelled = cancelled;
                state.timed_out = timed_out;
            }
            let listed = shell
                .call("ssmcp.exec.list", json!({"compact":true}))
                .await
                .unwrap();
            let row = &listed["jobs"][0];
            assert_eq!(row["state"], expected);
            assert_eq!(row["exit_code"], json!(code));
            assert_eq!(row["exit_signal"], json!(signal));
            assert_eq!(row["error"], json!(error));
            assert_eq!(row["cancelled"], cancelled);
            assert_eq!(row["timed_out"], timed_out);
            assert_eq!(row["duration_ms"], duration);
        }
    }

    #[tokio::test]
    async fn job_list_rejects_invalid_options_without_mutation() {
        let shell = Shell::new();
        let job = completed_job(&shell.output);
        shell.registry().jobs.insert(job.id.clone(), job);
        let before = shell.call("ssmcp.exec.list", json!({})).await.unwrap();
        for args in [
            json!({"limit":0}),
            json!({"limit":MAX_RETAINED + 1}),
            json!({"limit":-1}),
            json!({"limit":1.5}),
            json!({"limit":"1"}),
            json!({"limit":null}),
            json!({"running_only":1}),
            json!({"running_only":null}),
            json!({"compact":"true"}),
            json!({"compact":null}),
            json!({"unexpected":true}),
            json!(null),
            json!([]),
            json!([1, false, true]),
            json!([null, false, true]),
        ] {
            assert!(
                shell.call("ssmcp.exec.list", args.clone()).await.is_err(),
                "{args}"
            );
        }
        let all = shell
            .call(
                "ssmcp.exec.list",
                json!({"limit":MAX_RETAINED,"running_only":false,"compact":false}),
            )
            .await
            .unwrap();
        assert_eq!(all["jobs"], before["jobs"]);
        assert_eq!(all["matched"], 1);
        assert_eq!(all["returned"], 1);
        assert_eq!(all["has_more"], false);
        assert_eq!(
            shell.call("ssmcp.exec.list", json!({})).await.unwrap(),
            before
        );
        assert_eq!(shell.slots.available_permits(), MAX_JOBS);
    }

    #[test]
    fn job_overview_preserves_unknown_outcomes_and_finished_duration() {
        let shell = Shell::new();
        let job = completed_job(&shell.output);
        shell.registry().jobs.insert(job.id.clone(), job.clone());
        let duration = shell.overview_jobs()["jobs"][0]["duration_ms"].clone();
        for (code, signal, error, cancelled, timed_out, expected) in [
            (None, None, None, false, false, "unknown"),
            (Some(0), None, None, false, false, "completed"),
            (Some(7), None, None, false, false, "failed"),
            (None, Some(15), None, false, false, "failed"),
            (None, None, Some("wait failed"), false, false, "failed"),
            (None, None, None, true, false, "cancelled"),
            (None, None, None, false, true, "timed_out"),
        ] {
            {
                let mut state = job.state();
                state.exit_code = code;
                state.exit_signal = signal;
                state.error = error.map(str::to_owned);
                state.cancelled = cancelled;
                state.timed_out = timed_out;
            }
            let observed = shell.overview_jobs();
            assert_eq!(observed["jobs"][0]["state"], expected);
            assert_eq!(observed["jobs"][0]["duration_ms"], duration);
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn linux_job_overview_reports_reaped_resource_usage() {
        // wait4 includes the pre-exec RSS high-water mark inherited at fork.
        // Other library tests can raise that floor above this fixture's 48 MiB.
        // Keep the original accounting assertions in a fresh, isolated process.
        const ISOLATED: &str = "SSMCP_STATISTICS_USAGE_ISOLATED";
        if std::env::var_os(ISOLATED).as_deref() != Some(std::ffi::OsStr::new("1")) {
            let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "backend::shell::tests::linux_job_overview_reports_reaped_resource_usage",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(ISOLATED, "1")
                .kill_on_drop(true);
            let output = tokio::time::timeout(Duration::from_secs(30), command.output())
                .await
                .expect("isolated job resource test timed out")
                .expect("could not start isolated job resource test");
            assert!(
                output.status.success(),
                "isolated job resource test failed: {}\nstdout:\n{}\nstderr:\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
            return;
        }
        let shell = Shell::new();
        let light = start_fixture(&shell, "next", 0).await;
        let heavy = start_fixture(&shell, "resource-load", 0).await;
        for id in [&light, &heavy] {
            let status = shell
                .call("ssmcp.exec.wait", json!({"job_id":id}))
                .await
                .unwrap();
            assert_eq!(status["exit_code"], 0);
        }
        let cancelled = start_fixture(&shell, "wait", 0).await;
        let status = shell
            .call("ssmcp.exec.cancel", json!({"job_id":cancelled}))
            .await
            .unwrap();
        assert_eq!(status["cancelled"], true);
        let failed = start_fixture(&shell, "resource-failure", 0).await;
        let status = shell
            .call("ssmcp.exec.wait", json!({"job_id":failed}))
            .await
            .unwrap();
        assert_eq!(status["exit_code"], 7);
        let timed = start_fixture(&shell, "wait", 50).await;
        let timed_status = shell
            .call("ssmcp.exec.wait", json!({"job_id":timed,"wait_ms":5000}))
            .await
            .unwrap();
        assert_eq!(timed_status["timed_out"], true);
        let signaled = shell
            .call(
                "ssmcp.exec.start",
                json!({"command":["/bin/sh","-c","kill -TERM $$"]}),
            )
            .await
            .unwrap();
        let signaled = signaled["job_id"].as_str().unwrap();
        let signal_status = shell
            .call("ssmcp.exec.wait", json!({"job_id":signaled,"wait_ms":5000}))
            .await
            .unwrap();
        assert_eq!(signal_status["exit_signal"], libc::SIGTERM);
        let remote = crate::runtime::call_scope::CallScope::from_relay_for_client(
            45,
            Some("remote"),
            1,
            None,
            None,
        )
        .unwrap();
        let hidden = remote.scope(start_fixture(&shell, "next", 0)).await;
        shell
            .call("ssmcp.exec.wait", json!({"job_id":hidden}))
            .await
            .unwrap();
        let jobs = shell.overview_jobs();
        let job = |id: &str| {
            jobs["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["job_id"] == id)
                .unwrap()
        };
        let measured =
            |id: &str, field: &str| job(id)[field].as_str().unwrap().parse::<u64>().unwrap();
        assert!(measured(&heavy, "cpu_us") > measured(&light, "cpu_us"));
        assert!(
            measured(&heavy, "peak_rss_bytes")
                >= measured(&light, "peak_rss_bytes") + 16 * 1024 * 1024
        );
        assert_eq!(job(&cancelled)["state"], "cancelled");
        assert_eq!(job(&failed)["state"], "failed");
        assert!(job(&failed)["cpu_us"].is_string());
        assert_eq!(job(&timed)["state"], "timed_out");
        assert!(measured(&timed, "duration_ms") >= 50);
        assert_eq!(job(signaled)["state"], "failed");
        assert_eq!(job(&hidden)["scope"], "remote");
        assert!(job(&hidden)["cpu_us"].is_null());
    }

    #[test]
    fn completion_wait_defaults_to_a_bounded_observation_deadline() {
        for args in [
            json!({"job_id":"fixture"}),
            json!({"job_id":"fixture","wait_ms":null}),
        ] {
            let before = Instant::now();
            let wait: Wait = parse(args).unwrap();
            let deadline = wait.deadline().unwrap();
            let after = Instant::now();
            let window = Duration::from_millis(crate::wire::MAX_OBSERVATION_WAIT_MS);
            assert!(deadline >= before + window && deadline <= after + window);
        }
        let zero: Wait = parse(json!({"job_id":"fixture","wait_ms":0})).unwrap();
        assert!(zero.deadline().unwrap() <= Instant::now());
        assert!(wait_deadline(crate::wire::MAX_OBSERVATION_WAIT_MS).is_ok());
        assert!(wait_deadline(crate::wire::MAX_OBSERVATION_WAIT_MS + 1).is_err());
    }

    #[tokio::test]
    async fn observation_limits_reject_excess_waits_without_changing_command_deadlines() {
        let shell = Shell::new();
        let id = start_fixture(&shell, "wait", 900_001).await;
        for name in ["ssmcp.exec.wait", "ssmcp.exec.read"] {
            assert!(
                shell
                    .call(
                        name,
                        json!({"job_id":id,"wait_ms":crate::wire::MAX_OBSERVATION_WAIT_MS+1})
                    )
                    .await
                    .unwrap_err()
                    .starts_with("wait_ms must be")
            );
        }
        let snapshot = shell
            .call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":0}))
            .await
            .unwrap();
        assert_eq!(snapshot["running"], true);
        assert_eq!(snapshot["wait_status"], "pending");
        assert_eq!(snapshot["timeout_ms"], 900_001);
        assert_eq!(snapshot["timed_out"], false);
        assert_eq!(snapshot["cancelled"], false);
        shell
            .call("ssmcp.exec.cancel", json!({"job_id":id}))
            .await
            .unwrap();
        shell.shutdown().await;
    }

    #[test]
    fn discovery_matches_observation_limits_and_keeps_execution_timeout_independent() {
        let tools = Shell::tools();
        for name in ["ssmcp.exec.wait", "ssmcp.exec.read"] {
            let descriptor = tools.iter().find(|tool| tool["name"] == name).unwrap();
            assert_eq!(
                descriptor["inputSchema"]["properties"]["wait_ms"]["maximum"],
                crate::wire::MAX_OBSERVATION_WAIT_MS
            );
        }
        let start = tools
            .iter()
            .find(|tool| tool["name"] == "ssmcp.exec.start")
            .unwrap();
        assert_eq!(
            start["inputSchema"]["properties"]["timeout_ms"]["default"],
            0
        );
        assert!(
            start["inputSchema"]["properties"]["timeout_ms"]
                .get("maximum")
                .is_none()
        );
    }

    #[tokio::test]
    async fn exec_title_rejection_precedes_job_creation() {
        let shell = Shell::new();
        for title in [
            json!(""),
            json!("   "),
            json!(" leading newline\n"),
            json!("title\twith tab"),
            json!("title\u{1b}[2J"),
            json!("title\u{7f}"),
            json!("title\u{2028}second line"),
            json!("title\u{2029}second paragraph"),
            json!("x".repeat(MAX_TITLE_CHARS + 1)),
            json!("界".repeat(MAX_TITLE_CHARS + 1)),
        ] {
            let error = shell
                .call(
                    "ssmcp.exec.start",
                    json!({"command":[std::env::current_exe().unwrap(),"--exact",
                        "backend::shell::tests::fixture_process","--nocapture"],
                        "env":{"SSMCP_SHELL_TEST_FIXTURE":"next"},
                        "title":title,"timeout_ms":1000}),
                )
                .await
                .unwrap_err();
            assert!(error.starts_with("title must contain"), "{error}");
            assert!(shell.registry().jobs.is_empty());
            assert_eq!(shell.slots.available_permits(), MAX_JOBS);
        }
        let events = shell
            .call("ssmcp.exec.events", json!({"wait_ms":0}))
            .await
            .unwrap();
        assert!(events["events"].as_array().unwrap().is_empty());
        assert_eq!(job_title(None).unwrap(), None);
        assert_eq!(
            job_title(Some("界".repeat(MAX_TITLE_CHARS))).unwrap(),
            Some("界".repeat(MAX_TITLE_CHARS))
        );
    }

    #[tokio::test]
    async fn exec_title_is_metadata_through_the_job_lifecycle() {
        let shell = Shell::new();
        let command = json!([
            std::env::current_exe().unwrap(),
            "--exact",
            "backend::shell::tests::fixture_process",
            "--nocapture"
        ]);
        let started = shell
            .call(
                "ssmcp.exec.start",
                json!({"command":command,"title":"  Read fixture output 中文  ",
                    "env":{"SSMCP_SHELL_TEST_FIXTURE":"next"},"timeout_ms":5000}),
            )
            .await
            .unwrap();
        let id = started["job_id"].as_str().unwrap();
        let finished = shell
            .call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":5000}))
            .await
            .unwrap();
        let read = shell
            .call("ssmcp.exec.read", json!({"job_id":id}))
            .await
            .unwrap();
        let listed = shell.call("ssmcp.exec.list", json!({})).await.unwrap();
        let listed = listed["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|job| job["job_id"] == id)
            .unwrap();
        for snapshot in [&started, &finished, &read["snapshot"], listed] {
            assert_eq!(snapshot["title"], "Read fixture output 中文");
            assert_eq!(snapshot["command"], command);
            assert_eq!(snapshot["job_id"], id);
            assert_eq!(snapshot["cwd"], started["cwd"]);
        }
        assert_eq!(finished["exit_code"], 0);
        assert_eq!(output(&read), "next");
        let events = shell
            .call("ssmcp.exec.events", json!({"max_events":256,"wait_ms":0}))
            .await
            .unwrap();
        let event = events["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| &record["event"])
            .find(|event| event["type"] == "exec.started")
            .unwrap();
        assert_eq!(event["title"], "Read fixture output 中文");
        assert_eq!(event["job_id"], id);
        assert_eq!(event["command"], command);
    }

    #[tokio::test]
    async fn failed_start_preserves_the_full_retained_history() {
        let shell = Shell::new();
        let store = OutputStore::global().unwrap();
        let jobs: Vec<_> = (0..MAX_RETAINED).map(|_| completed_job(&store)).collect();
        for job in &jobs {
            shell.registry().jobs.insert(job.id.clone(), job.clone());
        }
        let missing = std::env::temp_dir().join(format!(
            "ssmcp-missing-executable-{}-{}",
            std::process::id(),
            NEXT_JOB.fetch_add(1, Ordering::Relaxed)
        ));
        assert!(
            shell
                .call("ssmcp.exec.start", json!({"command":[missing]}))
                .await
                .is_err()
        );
        let registry = shell.registry();
        assert_eq!(registry.jobs.len(), MAX_RETAINED);
        assert!(jobs.iter().all(|job| registry.jobs.contains_key(&job.id)));
        assert_eq!(shell.slots.available_permits(), MAX_JOBS);
    }

    #[test]
    fn memory_output_reads_progress_with_a_busy_blocking_pool() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let shell =
                Shell::with_workspace(std::env::current_dir().unwrap(), isolated_output()).unwrap();
            let payloads = [
                vec![0, 255, b'\n', b'x'],
                (0..8193).map(|i| (i % 251) as u8).collect(),
            ];
            let mut jobs = Vec::new();
            for payload in payloads {
                let job = completed_job(&shell.output);
                {
                    let mut state = job.state();
                    state.stdout = Output::new(&shell.output, format!("job:{}:stdout", job.id));
                    state.stdout.append(&payload);
                    state.stdout.finish(None);
                    assert_eq!(
                        state.stdout.capture.is_spilled(),
                        payload.len() > COMPLETED_INLINE_BYTES
                    );
                    state.stderr = Output::new(&shell.output, format!("job:{}:stderr", job.id));
                    state.stderr.append(b"stderr");
                    state.stderr.finish(None);
                }
                shell.registry().jobs.insert(job.id.clone(), job.clone());
                jobs.push((job, payload));
            }
            let (ready, started) = tokio::sync::oneshot::channel();
            let (release, parked) = std::sync::mpsc::channel::<()>();
            let busy = tokio::task::spawn_blocking(move || {
                let _ = ready.send(());
                let _ = parked.recv_timeout(Duration::from_secs(10));
            });
            started.await.unwrap();
            let pages = timeout(
                Duration::from_secs(2),
                futures_util::future::join_all(jobs.iter().map(|(job, _)| {
                    shell.call(
                        "ssmcp.exec.read",
                        json!({"job_id":job.id,"stdout_cursor":1}),
                    )
                })),
            )
            .await;
            // Release the worker even when a regression leaves reads queued behind it.
            let _ = release.send(());
            busy.await.unwrap();
            shell.shutdown().await;
            let pages = pages.expect("memory output reads must not queue behind blocking work");
            for ((job, payload), page) in jobs.iter().zip(pages) {
                let page = page.unwrap();
                assert_eq!(page["job_id"], job.id);
                assert_eq!(page["stdout_base64"], STANDARD.encode(&payload[1..]));
                assert_eq!(page["stdout_cursor"], payload.len() as u64);
                assert_eq!(page["stdout_truncated"], false);
                assert_eq!(page["stdout_eof"], true);
                assert_eq!(page["stderr"], "stderr");
                assert_eq!(page["stderr_cursor"], 6);
                assert_eq!(page["stderr_eof"], true);
                assert_eq!(page["running"], false);
                assert_eq!(page["snapshot"]["exit_code"], 0);
            }
        });
    }

    #[tokio::test]
    async fn retained_completed_output_is_bounded_and_reads_exact_memory_ranges() {
        let store = isolated_output();
        let shell = Shell::with_workspace(std::env::current_dir().unwrap(), store).unwrap();
        let payload: Vec<u8> = (0..MAX_OUTPUT + 137).map(|i| (i % 251) as u8).collect();
        let reversed: Vec<u8> = payload.iter().rev().copied().collect();
        let mut jobs = Vec::new();
        for _ in 0..MAX_RETAINED {
            let job = completed_job(&shell.output);
            {
                let mut state = job.state();
                state.stdout = Output::new(&shell.output, format!("job:{}:stdout", job.id));
                state.stderr = Output::new(&shell.output, format!("job:{}:stderr", job.id));
                state.stdout.append(&payload);
                assert_eq!(state.stdout.bytes.len(), MAX_OUTPUT);
                state.stdout.finish(None);
                state.stderr.append(&reversed);
                state.stderr.finish(None);
                for output in [&state.stdout, &state.stderr] {
                    assert_eq!(output.bytes.capacity(), 0);
                    assert!(output.capture.inline_bytes().is_empty());
                    assert!(output.read_from_capture);
                    assert_eq!(output.metadata()["start_cursor"], 0);
                    assert_eq!(output.metadata()["truncated"], false);
                    assert!(output.capture.metadata().unwrap().complete);
                }
            }
            shell.registry().jobs.insert(job.id.clone(), job.clone());
            jobs.push(job);
        }
        assert_eq!(shell.registry().jobs.len(), MAX_RETAINED);

        let id = &jobs[0].id;
        let mut cursor = 0;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        loop {
            let page = shell
                .call(
                    "ssmcp.exec.read",
                    json!({
                        "job_id":id,"stdout_cursor":cursor,"stderr_cursor":cursor,"max_bytes":32768
                    }),
                )
                .await
                .unwrap();
            stdout.extend(
                STANDARD
                    .decode(page["stdout_base64"].as_str().unwrap())
                    .unwrap(),
            );
            stderr.extend(
                STANDARD
                    .decode(page["stderr_base64"].as_str().unwrap())
                    .unwrap(),
            );
            assert_eq!(page["stdout_truncated"], false);
            assert_eq!(page["stderr_truncated"], false);
            assert_eq!(page["stdout_cursor"], page["stderr_cursor"]);
            cursor = page["stdout_cursor"].as_u64().unwrap();
            if page["stdout_eof"] == true {
                assert_eq!(page["stderr_eof"], true);
                break;
            }
            assert!(cursor < payload.len() as u64);
        }
        assert_eq!(stdout, payload);
        assert_eq!(stderr, reversed);
        for (offset, limit) in [(17, 29), (payload.len() - 11, 127), (payload.len(), 127)] {
            let page = shell
                .call(
                    "ssmcp.exec.read",
                    json!({
                        "job_id":id,"stdout_cursor":offset,"stderr_cursor":offset,"max_bytes":limit
                    }),
                )
                .await
                .unwrap();
            let end = payload.len().min(offset + limit);
            assert_eq!(
                STANDARD
                    .decode(page["stdout_base64"].as_str().unwrap())
                    .unwrap(),
                payload[offset..end]
            );
            assert_eq!(page["stdout_cursor"], end);
            assert_eq!(page["stdout_eof"], end == payload.len());
        }
        shell.shutdown().await;
    }

    #[test]
    fn completed_small_output_keeps_only_one_inline_copy() {
        let store = isolated_output();
        let mut output = Output::new(&store, "small-completed-fixture".into());
        let data = vec![b'x'; COMPLETED_INLINE_BYTES];
        output.append(&data);
        output.finish(None);
        assert_eq!(output.bytes.capacity(), 0);
        assert_eq!(output.capture.inline_bytes(), data);
        assert!(!output.capture.is_spilled());
        assert_eq!(
            output.read(0, 32768).unwrap(),
            (data, COMPLETED_INLINE_BYTES as u64, false)
        );
    }

    #[test]
    fn failed_capture_preserves_the_tail_and_evicted_memory_output_returns_errors() {
        let store = isolated_output();
        let data = vec![b'x'; MAX_OUTPUT + 137];
        let mut failed = Output::new(&store, "failed-completed-fixture".into());
        failed.append(&data);
        failed.finish(Some("fixture capture failure".into()));
        assert!(!failed.read_from_capture);
        assert_eq!(failed.bytes.len(), MAX_OUTPUT);
        assert_eq!(failed.read(0, 127).unwrap(), (vec![b'x'; 127], 264, true));
        assert_eq!(failed.metadata()["error"], "fixture capture failure");
        assert!(!failed.capture.metadata().unwrap().complete);

        let mut retained = Output::new(&store, "evicted-completed-fixture".into());
        retained.append(&data);
        retained.finish(None);
        assert!(retained.read_from_capture);
        assert!(retained.capture.metadata().unwrap().path.is_none());
        assert_eq!(
            retained.read(0, 127).unwrap(),
            (vec![b'x'; 127], 127, false)
        );
        // Fill the real shared memory budget so completed output is evicted by
        // the same policy used in production, without modifying private state.
        let pressure = vec![b'p'; crate::output::ARTIFACT_BYTES as usize];
        for index in 0..crate::output::RETAINED_BYTES.div_ceil(crate::output::ARTIFACT_BYTES) {
            let mut capture = store.capture(format!("quota-pressure-{index}"));
            capture.push(&pressure).unwrap();
            capture.finish().unwrap();
        }
        assert!(!retained.capture.metadata().unwrap().complete);
        assert!(
            retained
                .read(0, 127)
                .unwrap_err()
                .contains("no longer retained")
        );
        assert!(
            retained
                .read(data.len() as u64, 127)
                .unwrap_err()
                .contains("no longer retained")
        );
    }

    #[tokio::test]
    async fn aborted_capture_is_finalized_as_incomplete() {
        let store = OutputStore::global().unwrap();
        let job = completed_job(&store);
        {
            let mut state = job.state();
            state.stdout = Output::new(&store, "aborted-capture-test".into());
            state
                .stdout
                .append(&vec![b'x'; crate::output::INLINE_BYTES + 1]);
        }
        let collector = command_task(std::future::pending::<()>()).unwrap();
        collector.abort();
        drain(Ok(collector), &job, "stdout").await;
        let snapshot = job.snapshot();
        assert_eq!(snapshot["stdout"]["eof"], true);
        assert_eq!(snapshot["stdout"]["artifact"]["complete"], false);
        assert!(
            snapshot["stdout"]["error"]
                .as_str()
                .unwrap()
                .contains("capture task failed")
        );
    }

    async fn start(shell: &Shell, command: &[&str], timeout_ms: u64) -> String {
        shell
            .call(
                "ssmcp.exec.start",
                json!({
                    "command":command,"timeout_ms":timeout_ms
                }),
            )
            .await
            .unwrap()["job_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    const OUTPUT_START: &str = "SSMCP_SHELL_FIXTURE_OUTPUT\n";

    async fn start_fixture(shell: &Shell, fixture: &str, timeout_ms: u64) -> String {
        start_fixture_with_input(shell, fixture, timeout_ms, "null").await
    }

    async fn start_fixture_with_input(
        shell: &Shell,
        fixture: &str,
        timeout_ms: u64,
        stdin: &str,
    ) -> String {
        shell
            .call(
                "ssmcp.exec.start",
                json!({
                    "command":[std::env::current_exe().unwrap(),"--exact",
                        "backend::shell::tests::fixture_process","--nocapture"],
                    "env":{"SSMCP_SHELL_TEST_FIXTURE":fixture},
                    "timeout_ms":timeout_ms,"stdin":stdin
                }),
            )
            .await
            .unwrap()["job_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn output(value: &Value) -> &str {
        value["stdout"]
            .as_str()
            .unwrap()
            .split_once(OUTPUT_START)
            .expect("the native command did not emit its output boundary")
            .1
    }

    // Re-exec the Rust test binary so the same process lifecycle regressions run
    // on Windows without relying on sh, sleep, printf or an external interpreter.
    #[test]
    fn fixture_process() {
        let Ok(fixture) = std::env::var("SSMCP_SHELL_TEST_FIXTURE") else {
            return;
        };
        if fixture == "stdin" {
            use std::io::Read;
            print!("{OUTPUT_START}");
            std::io::stdout().flush().unwrap();
            let mut bytes = [0u8; 4096];
            loop {
                let size = std::io::stdin().read(&mut bytes).unwrap();
                if size == 0 {
                    break;
                }
                std::io::stdout().write_all(&bytes[..size]).unwrap();
                std::io::stdout().flush().unwrap();
            }
            std::process::exit(0);
        }
        #[cfg(target_os = "linux")]
        if fixture == "resource-load" {
            let mut memory = vec![0u8; 48 * 1024 * 1024];
            for page in memory.chunks_mut(4096) {
                page[0] = 1;
            }
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(200) {
                std::hint::black_box(&mut memory);
            }
            std::process::exit(0);
        }
        #[cfg(target_os = "linux")]
        if fixture == "resource-failure" {
            std::process::exit(7);
        }
        let (stdout, stderr) = match fixture.as_str() {
            "alpha" | "beta" => {
                std::thread::sleep(Duration::from_millis(250));
                (fixture.clone(), format!("{fixture}-err"))
            }
            "retained" | "next" => (fixture, String::new()),
            "wait" => {
                std::thread::sleep(Duration::from_secs(60));
                (String::new(), String::new())
            }
            _ => panic!("unknown native command fixture"),
        };
        print!("{OUTPUT_START}{stdout}");
        eprint!("{stderr}");
        std::io::stdout().flush().unwrap();
        std::io::stderr().flush().unwrap();
        // Avoid libtest's trailing report so bytes after the boundary are exact.
        std::process::exit(0);
    }

    #[tokio::test]
    async fn piped_stdin_preserves_unicode_binary_bytes_and_independent_eof() {
        let shell = Shell::new();
        let one = start_fixture_with_input(&shell, "stdin", 5000, "pipe").await;
        let two = start_fixture_with_input(&shell, "stdin", 5000, "pipe").await;
        let text = "你好，shell 🦀\n";
        let first = shell
            .call("ssmcp.exec.write", json!({"job_id":one,"data":text}))
            .await
            .unwrap();
        assert_eq!(first["written"], text.len());
        assert_eq!(first["closed"], false);
        let binary = [0, 255, 13, 10, 128];
        let second = shell
            .call(
                "ssmcp.exec.write",
                json!({"job_id":one,"data_base64":STANDARD.encode(binary),"close_stdin":true}),
            )
            .await
            .unwrap();
        assert_eq!(second["written"], binary.len());
        assert_eq!(second["closed"], true);
        assert_eq!(second["stdin"]["bytes_written"], text.len() + binary.len());
        assert_eq!(
            shell
                .call("ssmcp.exec.status", json!({"job_id":two}))
                .await
                .unwrap()["stdin"]["open"],
            true
        );
        shell
            .call(
                "ssmcp.exec.write",
                json!({"job_id":two,"data":"second","close_stdin":true}),
            )
            .await
            .unwrap();
        for job in [&one, &two] {
            let status = shell
                .call("ssmcp.exec.wait", json!({"job_id":job,"wait_ms":5000}))
                .await
                .unwrap();
            assert_eq!(status["exit_code"], 0, "{status}");
        }
        let out = shell
            .call("ssmcp.exec.read", json!({"job_id":one}))
            .await
            .unwrap();
        let out = STANDARD
            .decode(out["stdout_base64"].as_str().unwrap())
            .unwrap();
        let position = out
            .windows(OUTPUT_START.len())
            .position(|part| part == OUTPUT_START.as_bytes())
            .unwrap()
            + OUTPUT_START.len();
        let expected = [text.as_bytes(), &binary].concat();
        assert_eq!(&out[position..], expected.as_slice());
        let other = shell
            .call("ssmcp.exec.read", json!({"job_id":two}))
            .await
            .unwrap();
        assert_eq!(output(&other), "second");
        let again = shell
            .call("ssmcp.exec.write", json!({"job_id":one,"close_stdin":true}))
            .await
            .unwrap();
        assert_eq!(again["written"], 0);
        assert_eq!(again["closed"], true);
        assert!(
            shell
                .call("ssmcp.exec.write", json!({"job_id":one,"data":"late"}))
                .await
                .is_err()
        );
        shell.shutdown().await;
    }

    #[tokio::test]
    async fn default_stdin_delivers_eof_and_invalid_input_does_not_write() {
        let shell = Shell::new();
        let job = shell.call("ssmcp.exec.start",json!({
            "command":[std::env::current_exe().unwrap(),"--exact","backend::shell::tests::fixture_process","--nocapture"],
            "env":{"SSMCP_SHELL_TEST_FIXTURE":"stdin"},"timeout_ms":5000
        })).await.unwrap()["job_id"].as_str().unwrap().to_owned();
        let ended = shell
            .call("ssmcp.exec.wait", json!({"job_id":job,"wait_ms":5000}))
            .await
            .unwrap();
        assert_eq!(ended["exit_code"], 0);
        assert_eq!(
            ended["stdin"],
            json!({"mode":"null","open":false,"bytes_written":0})
        );
        assert!(
            shell
                .call("ssmcp.exec.write", json!({"job_id":job,"data":"disabled"}))
                .await
                .is_err()
        );

        let job = start_fixture_with_input(&shell, "stdin", 5000, "pipe").await;
        for mut args in [
            json!({"data":"x","data_base64":"eA=="}),
            json!({"data_base64":"@@@="}),
            json!({"data":"界".repeat(MAX_INPUT / 3 + 1)}),
            json!({"data_base64":STANDARD.encode(vec![0;MAX_INPUT+1])}),
            json!({"data":"x","wait_ms":MAX_INPUT_WAIT+1}),
            json!({}),
        ] {
            args["job_id"] = json!(job);
            assert!(shell.call("ssmcp.exec.write", args).await.is_err());
        }
        assert_eq!(
            shell
                .call("ssmcp.exec.status", json!({"job_id":job}))
                .await
                .unwrap()["stdin"]["bytes_written"],
            0
        );
        shell
            .call("ssmcp.exec.write", json!({"job_id":job,"close_stdin":true}))
            .await
            .unwrap();
        assert_eq!(
            shell
                .call("ssmcp.exec.wait", json!({"job_id":job,"wait_ms":5000}))
                .await
                .unwrap()["exit_code"],
            0
        );
        shell.shutdown().await;
    }

    type StdinWriter<'a> =
        std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + 'a>>;

    async fn poll_once<F: std::future::Future + ?Sized>(
        mut future: std::pin::Pin<&mut F>,
    ) -> std::task::Poll<F::Output> {
        std::future::poll_fn(|cx| std::task::Poll::Ready(future.as_mut().poll(cx))).await
    }

    async fn pending_stdin_writer<'a>(shell: &'a Shell, id: &str) -> StdinWriter<'a> {
        let job = shell.job(id).unwrap();
        for _ in 0..64 {
            let mut writer: StdinWriter<'a> = Box::pin(shell.call(
                "ssmcp.exec.write",
                json!({"job_id":id,"data":"x".repeat(MAX_INPUT),"wait_ms":5000}),
            ));
            loop {
                match poll_once(writer.as_mut()).await {
                    std::task::Poll::Ready(result) => {
                        let result = result.unwrap();
                        assert_eq!(result["closed"], false);
                        assert_eq!(result["timed_out"], false);
                        assert_eq!(result["written"], MAX_INPUT);
                        assert_eq!(result["remaining_bytes"], 0);
                        break;
                    }
                    std::task::Poll::Pending => {
                        assert!(job.state().running);
                        assert!(!*job.input_stopped.borrow());
                        // Pending can mean cooperative scheduling, or Windows'
                        // buffered background write. Only retain a request that
                        // has acquired stdin, and keep that exact future alive:
                        // a timed-out request says nothing about the next one.
                        if job.stdin.try_lock().is_err() {
                            return writer;
                        }
                        tokio::task::yield_now().await;
                    }
                }
            }
        }
        panic!("the non-reading fixture must eventually suspend a stdin writer");
    }

    async fn wait_for_input_stop(job: &Job) {
        let mut stopped = job.input_stopped.subscribe();
        timeout(Duration::from_secs(3), stopped.wait_for(|stopped| *stopped))
            .await
            .expect("the supervisor must stop input before awaiting the held stdin lock")
            .unwrap();
    }

    #[tokio::test]
    async fn cancelling_a_job_interrupts_blocked_and_queued_stdin_writers() {
        let shell = Shell::new();
        let job = start_fixture_with_input(&shell, "wait", 10000, "pipe").await;
        let state = shell.job(&job).unwrap();
        let blocked = pending_stdin_writer(&shell, &job).await;
        let queued = shell.call(
            "ssmcp.exec.write",
            json!({"job_id":job,"data":"queued","wait_ms":5000}),
        );
        tokio::pin!(queued);
        assert!(poll_once(queued.as_mut()).await.is_pending());
        assert!(state.stdin.try_lock().is_err());

        let cancelled = shell.call("ssmcp.exec.cancel", json!({"job_id":job}));
        tokio::pin!(cancelled);
        assert!(poll_once(cancelled.as_mut()).await.is_pending());
        // Retain both pending futures and the writer's lock until the
        // supervisor publishes the stop. This exercises the cancellation
        // ordering without relying on pipe capacity or a millisecond race.
        wait_for_input_stop(&state).await;
        let (cancelled, blocked, queued) = timeout(Duration::from_secs(3), async {
            tokio::join!(cancelled, blocked, queued)
        })
        .await
        .expect("stdin backpressure must not stall job cancellation");
        assert_eq!(cancelled.unwrap()["cancelled"], true);
        assert_eq!(blocked.unwrap()["closed"], true);
        assert_eq!(queued.unwrap()["closed"], true);
        shell.shutdown().await;
    }

    #[tokio::test]
    async fn an_execution_deadline_interrupts_a_blocked_stdin_writer() {
        let shell = Shell::new();
        let job = start_fixture_with_input(&shell, "wait", 500, "pipe").await;
        let writer = pending_stdin_writer(&shell, &job).await;
        // Keep the actual pending request alive across the execution deadline.
        // In particular, do not discard a short write timeout and assume that
        // a subsequent write must block on Windows' asynchronous pipe buffer.
        wait_for_input_stop(&shell.job(&job).unwrap()).await;
        let result = timeout(Duration::from_secs(3), writer)
            .await
            .expect("execution deadline must wake stdin writer")
            .unwrap();
        assert_eq!(result["closed"], true);
        let status = shell
            .call("ssmcp.exec.wait", json!({"job_id":job,"wait_ms":3000}))
            .await
            .unwrap();
        assert_eq!(status["timed_out"], true);
        assert_eq!(status["stdin"]["open"], false);
        shell.shutdown().await;
    }

    #[tokio::test]
    async fn independent_jobs_run_concurrently_and_keep_streams_separate() {
        let shell = Shell::new();
        let a = start_fixture(&shell, "alpha", 5000).await;
        let b = start_fixture(&shell, "beta", 5000).await;
        let status = shell
            .call("ssmcp.exec.status", json!({"job_id":a}))
            .await
            .unwrap();
        assert_eq!(status["running"], true);
        shell
            .call("ssmcp.exec.wait", json!({"job_id":a,"wait_ms":5000}))
            .await
            .unwrap();
        shell
            .call("ssmcp.exec.wait", json!({"job_id":b,"wait_ms":5000}))
            .await
            .unwrap();
        let first = shell
            .call("ssmcp.exec.read", json!({"job_id":a}))
            .await
            .unwrap();
        let second = shell
            .call("ssmcp.exec.read", json!({"job_id":b}))
            .await
            .unwrap();
        assert_eq!(output(&first), "alpha");
        assert_eq!(first["stderr"], "alpha-err");
        assert_eq!(output(&second), "beta");
        assert_eq!(second["stderr"], "beta-err");
        assert_eq!(
            shell
                .call("ssmcp.exec.status", json!({"job_id":a}))
                .await
                .unwrap()["exit_code"],
            0
        );
        shell.shutdown().await;
    }

    #[tokio::test]
    async fn jobs_support_timeout_cancellation_and_client_isolation() {
        let one = Shell::new();
        let two = Shell::new();
        let timeout_job = start_fixture(&one, "wait", 100).await;
        let timed = one
            .call(
                "ssmcp.exec.wait",
                json!({"job_id":timeout_job,"wait_ms":5000}),
            )
            .await
            .unwrap();
        assert_eq!(timed["timed_out"], true);
        let cancel_job = start_fixture(&one, "wait", 5000).await;
        assert!(
            two.call("ssmcp.exec.status", json!({"job_id":cancel_job}))
                .await
                .is_err()
        );
        let cancelled = one
            .call("ssmcp.exec.cancel", json!({"job_id":cancel_job}))
            .await
            .unwrap();
        assert_eq!(cancelled["cancelled"], true);
        one.shutdown().await;
        two.shutdown().await;
    }
    fn python() -> &'static str {
        if cfg!(windows) { "python" } else { "python3" }
    }
    fn newline() -> &'static str {
        if cfg!(windows) { "\r\n" } else { "\n" }
    }
    async fn py(shell: &Shell, code: &str) -> String {
        start(shell, &[python(), "-u", "-c", code], 0).await
    }
    async fn observe_fixture_completion(shell: &Shell, id: &str) -> Value {
        timeout(Duration::from_secs(10), async {
            loop {
                // A bounded wait window can expire while the same job remains
                // live. Observe its terminal state; never restart the command
                // or retry a failed terminal result until an assertion passes.
                let state = shell
                    .call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":250}))
                    .await
                    .unwrap();
                if state["running"] == false {
                    return state;
                }
            }
        })
        .await
        .expect("fixture job must reach a terminal state within ten seconds")
    }

    #[tokio::test]
    async fn fixture_completion_observes_the_same_job_and_preserves_terminal_failure() {
        let shell = Shell::new();
        let id = start_fixture_with_input(&shell, "stdin", 15000, "pipe").await;
        let pending = shell
            .call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":0}))
            .await
            .unwrap();
        assert_eq!(pending["running"], true);
        assert_eq!(pending["wait_timed_out"], true);
        assert!(pending["exit_code"].is_null());
        shell
            .call("ssmcp.exec.write", json!({"job_id":id,"close_stdin":true}))
            .await
            .unwrap();
        let done = observe_fixture_completion(&shell, &id).await;
        assert_eq!(done["job_id"], id);
        assert_eq!(done["running"], false);
        assert_eq!(done["exit_code"], 0, "{done}");
        let failed = py(&shell, "raise SystemExit(7)").await;
        let done = observe_fixture_completion(&shell, &failed).await;
        assert_eq!(done["job_id"], failed);
        assert_eq!(
            done["exit_code"], 7,
            "terminal failure must never be retried"
        );
        let jobs = shell.call("ssmcp.exec.list", json!({})).await.unwrap();
        assert_eq!(jobs["jobs"].as_array().unwrap().len(), 2);
        shell.shutdown().await;
    }

    #[tokio::test]
    async fn completion_waiters_sleep_through_output_until_the_job_exits() {
        use std::future::Future;
        use std::sync::atomic::AtomicUsize;
        use std::task::{Context, Wake, Waker};

        #[derive(Default)]
        struct WakeCount(AtomicUsize);
        impl Wake for WakeCount {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
            fn wake_by_ref(self: &Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        let shell = Shell::new();
        let id = start_fixture_with_input(&shell, "stdin", 30_000, "pipe").await;
        let counter = Arc::new(WakeCount::default());
        let waker = Waker::from(counter.clone());
        let mut waiters: Vec<_> = (0..16)
            .map(|_| Box::pin(shell.call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":30_000}))))
            .collect();
        let mut cursor = 0;
        for _ in 0..8 {
            for wait in &mut waiters {
                assert!(
                    wait.as_mut()
                        .poll(&mut Context::from_waker(&waker))
                        .is_pending()
                );
            }
            shell
                .call("ssmcp.exec.write", json!({"job_id":id,"data":"!"}))
                .await
                .unwrap();
            // Acknowledge this echo before writing the next. Startup output can
            // arrive first when the fixture runs under the test harness.
            loop {
                let page = shell
                    .call(
                        "ssmcp.exec.read",
                        json!({
                            "job_id":id, "stdout_cursor":cursor, "wait_ms":5000
                        }),
                    )
                    .await
                    .unwrap();
                let next = page["stdout_cursor"].as_u64().unwrap();
                assert!(next > cursor, "echo fixture stopped making progress");
                cursor = next;
                if page["stdout"].as_str().unwrap().ends_with('!') {
                    break;
                }
            }
        }
        let output_wakes = counter.0.load(Ordering::Relaxed);
        shell
            .call("ssmcp.exec.write", json!({"job_id":id,"close_stdin":true}))
            .await
            .unwrap();
        for wait in waiters {
            let done = wait.await.unwrap();
            assert_eq!(done["exit_code"], 0, "{done}");
        }
        assert_eq!(output_wakes, 0, "output woke completion-only waiters");
    }

    #[tokio::test]
    async fn native_completion_wait_is_targeted_and_droppable() {
        let shell = Shell::new();
        let other_connection = Shell::new();
        let job_id = start(
            &shell,
            &[python(), "-u", "-c", "import time; time.sleep(10)"],
            900_001,
        )
        .await;
        assert!(
            tokio::time::timeout(
                Duration::from_millis(20),
                shell.call("ssmcp.exec.wait", json!({"job_id":job_id})),
            )
            .await
            .is_err()
        );
        let wait = shell.call("ssmcp.exec.wait", json!({"job_id":job_id}));
        tokio::pin!(wait);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut wait)
                .await
                .is_err()
        );
        assert!(
            other_connection
                .call("ssmcp.exec.wait", json!({"job_id":job_id}))
                .await
                .is_err()
        );
        let sibling = py(&shell, "print('unrelated')").await;
        assert_eq!(
            shell
                .call("ssmcp.exec.wait", json!({"job_id":sibling}))
                .await
                .unwrap()["exit_code"],
            0
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut wait)
                .await
                .is_err()
        );
        let zero = shell
            .call("ssmcp.exec.wait", json!({"job_id":job_id,"wait_ms":0}))
            .await
            .unwrap();
        assert_eq!(zero["wait_timed_out"], true);
        shell
            .call("ssmcp.exec.cancel", json!({"job_id":job_id}))
            .await
            .unwrap();
        let result = wait.await.unwrap();
        assert_eq!(result["cancelled"], true);
        assert_eq!(result["wait_timed_out"], false);
        let already = shell
            .call("ssmcp.exec.wait", json!({"job_id":job_id}))
            .await
            .unwrap();
        assert_eq!(already["cancelled"], true);
    }

    #[tokio::test]
    #[ignore = "real 61-second or 305-second command observed through windows of at most 55 seconds"]
    async fn native_completion_observations_stay_bounded_beyond_sixty_seconds() {
        let shell = Shell::new();
        let seconds = match std::env::var("SSMCP_TEST_NATIVE_WAIT_SECONDS").as_deref() {
            Ok("305") => 305,
            Err(std::env::VarError::NotPresent) => 61,
            _ => panic!("set SSMCP_TEST_NATIVE_WAIT_SECONDS to 305 or leave it unset"),
        };
        let code = format!("import time; time.sleep({seconds}); print('long wait complete')");
        let id = py(&shell, &code).await;
        let started = Instant::now();
        let mut windows = 0;
        let result = loop {
            windows += 1;
            let result = tokio::time::timeout(
                Duration::from_millis(MAX_READ_WAIT + 5000),
                shell.call("ssmcp.exec.wait", json!({"job_id":id})),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(result["job_id"], id);
            if result["running"] == false {
                break result;
            }
            assert_eq!(result["wait_status"], "pending");
            assert_eq!(result["wait_timed_out"], true);
            assert_eq!(result["timeout_ms"], 0);
        };
        assert!(windows >= 2);
        assert!(started.elapsed() > Duration::from_secs(seconds - 1));
        assert_eq!(result["running"], false);
        assert_eq!(result["exit_code"], 0);
        assert_eq!(result["wait_timed_out"], false);
    }

    #[tokio::test]
    #[ignore = "real 61-second command with multiple short observation windows"]
    async fn native_completion_windows_resume_the_same_job() {
        let shell = Shell::new();
        let id = py(&shell, "import time; time.sleep(61); print('once')").await;
        let started = Instant::now();
        for _ in 0..3 {
            let pending = shell
                .call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":20_000}))
                .await
                .unwrap();
            assert_eq!(pending["job_id"], id);
            assert_eq!(pending["wait_status"], "pending");
            assert_eq!(pending["wait_timed_out"], true);
            assert_eq!(pending["running"], true);
        }
        // Deliberately let the process complete while there is no outstanding wait.
        tokio::time::sleep_until(started + Duration::from_secs(62)).await;
        let next = shell
            .call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":20_000}))
            .await
            .unwrap();
        assert_eq!(next["job_id"], id);
        assert_eq!(next["wait_status"], "ready");
        assert_eq!(next["wait_timed_out"], false);
        assert_eq!(next["exit_code"], 0);
        let output = shell
            .call("ssmcp.exec.read", json!({"job_id":id}))
            .await
            .unwrap();
        assert_eq!(output["stdout"], format!("once{}", newline()));
        let repeated = shell
            .call("ssmcp.exec.wait", json!({"job_id":id}))
            .await
            .unwrap();
        assert_eq!(repeated["job_id"], id);
        assert_eq!(repeated["exit_code"], 0);
        assert!(started.elapsed() > Duration::from_secs(60));
    }

    #[tokio::test]
    async fn waits_keep_work_running_and_completed_jobs_remain_available() {
        let shell = Shell::new();
        let id = py(&shell, "import time; time.sleep(.3); print('retained')").await;
        let wait = shell
            .call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":1}))
            .await
            .unwrap();
        assert_eq!(wait["running"], true);
        assert_eq!(wait["wait_timed_out"], true);
        assert!(
            shell
                .call("ssmcp.exec.forget", json!({"job_id":id}))
                .await
                .is_err()
        );
        shell
            .call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":5000}))
            .await
            .unwrap();
        let next = py(&shell, "print('next')").await;
        let first = shell
            .call("ssmcp.exec.read", json!({"job_id":id}))
            .await
            .unwrap();
        assert_eq!(first["stdout"], format!("retained{}", newline()));
        assert_eq!(first["exit_code"], 0);
        assert_eq!(first["snapshot"]["state"], "completed");
        assert_eq!(
            shell
                .call("ssmcp.exec.forget", json!({"job_id":id}))
                .await
                .unwrap()["forgotten"],
            true
        );
        assert!(
            shell
                .call("ssmcp.exec.status", json!({"job_id":id}))
                .await
                .is_err()
        );
        shell
            .call("ssmcp.exec.wait", json!({"job_id":next,"wait_ms":5000}))
            .await
            .unwrap();
        shell.shutdown().await;
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn completed_job_releases_capacity_before_reporting_finished() {
        let store = isolated_output();
        let shell = Shell::with_workspace(std::env::current_dir().unwrap(), store).unwrap();
        let occupied = shell
            .slots
            .clone()
            .acquire_many_owned((MAX_JOBS - 1) as u32)
            .await
            .unwrap();
        let id = start_fixture_with_input(&shell, "stdin", 15000, "pipe").await;
        // Consume the fixture's initial output before taking the observation
        // lock. Closing its stdin then exits without emitting any further bytes.
        timeout(Duration::from_secs(5), async {
            let mut stdout = String::new();
            let mut cursor = 0;
            loop {
                let page = shell
                    .call(
                        "ssmcp.exec.read",
                        json!({"job_id":id,"stdout_cursor":cursor,"wait_ms":100}),
                    )
                    .await
                    .unwrap();
                stdout.push_str(page["stdout"].as_str().unwrap());
                cursor = page["stdout_cursor"].as_u64().unwrap();
                if stdout.contains(OUTPUT_START) {
                    break;
                }
            }
        })
        .await
        .expect("stdin fixture must be ready before holding its observation lock");

        let job = shell.job(&id).unwrap();
        let slots = shell.slots.clone();
        let (cancel, cancelled) = std::sync::mpsc::channel::<()>();
        let (locked, acquired) = tokio::sync::oneshot::channel();
        let (finished, completion) = tokio::sync::oneshot::channel();
        // This OS thread observes and releases the gate itself. It never needs
        // a blocked Tokio worker or timer to advance before dropping the mutex.
        let observer = std::thread::spawn(move || {
            let result = {
                let _observation = job.observation.lock().unwrap();
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                let _ = locked.send(());
                loop {
                    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                    if remaining.is_zero() {
                        break Err("observation gate reached its independent cleanup deadline");
                    }
                    // snapshot() is also used by the public exec.status path.
                    let state = job.snapshot();
                    if state["running"] == false {
                        break Ok((state, slots.available_permits()));
                    }
                    // Dropping the test future closes this channel and releases
                    // the guard even when the async path panics or is cancelled.
                    match cancelled.recv_timeout(remaining.min(Duration::from_millis(1))) {
                        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            break Err("observation gate was cancelled");
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
            };
            // Publish only after the observation mutex guard has been dropped.
            let _ = finished.send(());
            result
        });
        timeout(Duration::from_secs(5), acquired)
            .await
            .expect("observation gate must acquire the existing mutex")
            .unwrap();
        shell
            .call("ssmcp.exec.write", json!({"job_id":id,"close_stdin":true}))
            .await
            .unwrap();
        completion.await.expect("observation gate thread stopped");
        let observed = observer.join().expect("observation gate thread failed");
        drop(cancel);

        // The gate is now open. Public status and a replacement native process
        // run without deliberately blocking any runtime worker.
        let public_state = shell.call("ssmcp.exec.status", json!({"job_id":id})).await;
        let replacement = if observed.is_ok() {
            Some(
                shell
                    .call(
                        "ssmcp.exec.start",
                        json!({
                            "command":[std::env::current_exe().unwrap(),"--exact",
                                "backend::shell::tests::fixture_process","--nocapture"],
                            "env":{"SSMCP_SHELL_TEST_FIXTURE":"next"},
                            "timeout_ms":5000
                        }),
                    )
                    .await,
            )
        } else {
            None
        };
        // Clean up every owned process and permit before checking the results.
        drop(occupied);
        shell.shutdown().await;

        let (completed, available_permits) = observed.expect("observation gate failed");
        assert_eq!(completed["exit_code"], 0);
        assert!(completed["error"].is_null(), "{completed}");
        assert_eq!(public_state.unwrap()["running"], false);
        assert_eq!(
            available_permits, 1,
            "a job reported complete while its execution permit was still held"
        );
        let replacement = replacement.unwrap();
        assert!(
            replacement.is_ok(),
            "the released execution slot must accept a new command: {replacement:?}"
        );
    }

    #[tokio::test]
    async fn rejected_capacity_never_executes_the_command() {
        let shell = Shell::new();
        let occupied = shell
            .slots
            .clone()
            .acquire_many_owned(MAX_JOBS as u32)
            .await
            .unwrap();
        let path = std::env::temp_dir().join(format!(
            "ssmcp-reject-{}-{}",
            std::process::id(),
            NEXT_JOB.fetch_add(1, Ordering::Relaxed)
        ));
        let command = vec![
            python().to_owned(),
            "-c".into(),
            "import pathlib,sys; pathlib.Path(sys.argv[1]).write_text('ran')".into(),
            path.to_string_lossy().into_owned(),
        ];
        assert!(
            shell
                .call("ssmcp.exec.start", json!({"command":command}))
                .await
                .is_err()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !path.exists(),
            "a rejected start must have no command side effects"
        );
        drop(occupied);
        let id = py(&shell, "print('slot released')").await;
        shell
            .call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":5000}))
            .await
            .unwrap();
        shell.shutdown().await;
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_read_status_wait_never_deadlock_and_output_is_exact() {
        let shell = Shell::new();
        let id = py(&shell, "import sys,time\nfor i in range(40):\n print(i); print(i,file=sys.stderr); time.sleep(.002)").await;
        timeout(Duration::from_secs(10), async {
            let reader = async {
                let (mut out,mut err)=(0,0);
                loop {
                    let page=shell.call("ssmcp.exec.read",json!({"job_id":id,"stdout_cursor":out,"stderr_cursor":err,"wait_ms":20})).await.unwrap();
                    out=page["stdout_cursor"].as_u64().unwrap(); err=page["stderr_cursor"].as_u64().unwrap();
                    if page["stdout_eof"]==true && page["stderr_eof"]==true { break; }
                }
            };
            let states=async { for _ in 0..100 { shell.call("ssmcp.exec.status",json!({"job_id":id})).await.unwrap(); tokio::task::yield_now().await; } };
            let waiter=observe_fixture_completion(&shell,&id);
            let (_,_,done)=tokio::join!(reader,states,waiter);
            assert_eq!(done["running"],false,"{done}");
            assert_eq!(done["wait_timed_out"],false,"{done}");
            assert_eq!(done["exit_code"],0,"{done}");
        }).await.expect("read/status/wait must make progress concurrently");
        let all = shell
            .call("ssmcp.exec.read", json!({"job_id":id}))
            .await
            .unwrap();
        let expected = (0..40)
            .map(|n| format!("{n}{}", newline()))
            .collect::<String>();
        assert_eq!(all["stdout"], expected);
        assert_eq!(all["stderr"], expected);
        shell.shutdown().await;
    }
    #[tokio::test]
    async fn spilled_output_remains_live_before_completion_and_is_not_replayed() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let shell = Shell::new();
        let script = format!(
            r#"import socket, sys
with socket.create_connection(("127.0.0.1", {port}), timeout=5) as gate:
    gate.settimeout(None)
    sys.stdout.write("line\n" * 600)
    sys.stdout.flush()
    gate.recv(1)
    print("AFTER_SPILL_MARKER", flush=True)
    gate.recv(1)
"#
        );
        let id = py(&shell, &script).await;
        let (mut gate, _) = timeout(Duration::from_secs(5), listener.accept())
            .await
            .expect("output fixture did not connect to its parent")
            .unwrap();
        drop(listener);
        // Observe the spill before permitting the marker, so pipe coalescing
        // cannot accidentally turn this into a pre-spill delivery test.
        timeout(Duration::from_secs(5), async {
            loop {
                let state = shell
                    .call("ssmcp.exec.status", json!({"job_id":id}))
                    .await
                    .unwrap();
                if state["stdout"]["artifact"].is_object() {
                    assert_eq!(state["running"], true);
                    assert!(state["stdout"]["artifact"]["lines"].as_u64().unwrap() >= 600);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("output fixture did not spill before its marker");
        timeout(Duration::from_secs(5), gate.write_all(b"\x01"))
            .await
            .expect("parent could not permit the post-spill marker")
            .unwrap();
        // Keep the child alive until the parent has observed live output.
        // Dropping this owned socket on failure also releases the child's recv.
        let mut cursor = 0;
        let mut markers = 0;
        timeout(Duration::from_secs(5), async {
            loop {
                let page = shell
                    .call(
                        "ssmcp.exec.events",
                        json!({"cursor":cursor,"max_events":256,"wait_ms":100}),
                    )
                    .await
                    .unwrap();
                cursor = page["next_cursor"].as_u64().unwrap();
                for record in page["events"].as_array().unwrap() {
                    let event = &record["event"];
                    if event["method"] == "command/exec/outputDelta"
                        && let Some(encoded) = event["params"]["deltaBase64"].as_str()
                    {
                        let bytes = STANDARD.decode(encoded).unwrap();
                        markers += String::from_utf8_lossy(&bytes)
                            .matches("AFTER_SPILL_MARKER")
                            .count();
                    }
                }
                if markers != 0 {
                    break;
                }
            }
        })
        .await
        .expect("post-spill output was not delivered live");
        assert_eq!(markers, 1);
        assert_eq!(
            shell
                .call("ssmcp.exec.status", json!({"job_id":id}))
                .await
                .unwrap()["running"],
            true
        );
        timeout(Duration::from_secs(5), gate.write_all(b"\x01"))
            .await
            .expect("parent could not release the output fixture")
            .unwrap();
        drop(gate);
        let finished = shell
            .call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":5000}))
            .await
            .unwrap();
        assert_eq!(finished["running"], false);
        assert_eq!(finished["exit_code"], 0);
        shell
            .call("ssmcp.exec.read", json!({"job_id":id}))
            .await
            .unwrap();
        shell
            .call("ssmcp.exec.read", json!({"job_id":id}))
            .await
            .unwrap();
        let remaining = shell
            .call(
                "ssmcp.exec.events",
                json!({"cursor":cursor,"max_events":256}),
            )
            .await
            .unwrap();
        for record in remaining["events"].as_array().unwrap() {
            if let Some(encoded) = record["event"]["params"]["deltaBase64"].as_str() {
                assert!(
                    !String::from_utf8_lossy(&STANDARD.decode(encoded).unwrap())
                        .contains("AFTER_SPILL_MARKER")
                );
            }
        }
        shell.shutdown().await;
    }

    #[tokio::test]
    async fn execution_cwd_is_bound_to_the_authorized_workspace() {
        let base = std::env::temp_dir().join(format!(
            "ssmcp-exec-root-{}-{}",
            std::process::id(),
            NEXT_JOB.fetch_add(1, Ordering::Relaxed)
        ));
        let root = base.join("workspace");
        let outside = base.join("outside");
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let shell =
            Shell::with_workspace(root.clone(), OutputStore::new_connection().unwrap()).unwrap();
        let command = json!([python(), "-u", "-c", "import os; print(os.getcwd())"]);
        for cwd in [outside.to_string_lossy().into_owned(), "../outside".into()] {
            assert!(
                shell
                    .call("ssmcp.exec.start", json!({"command":command,"cwd":cwd}))
                    .await
                    .is_err()
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
            assert!(
                shell
                    .call(
                        "ssmcp.exec.start",
                        json!({"command":command,"cwd":"escape"})
                    )
                    .await
                    .is_err()
            );
        }
        let job = shell
            .call(
                "ssmcp.exec.start",
                json!({"command":command,"cwd":"nested"}),
            )
            .await
            .unwrap();
        let id = job["job_id"].as_str().unwrap();
        assert_eq!(
            job["cwd"],
            json!(root.join("nested").canonicalize().unwrap())
        );
        let done = observe_fixture_completion(&shell, id).await;
        assert_eq!(done["wait_timed_out"], false, "{done}");
        assert_eq!(done["exit_code"], 0, "{done}");
        let result = shell
            .call("ssmcp.exec.read", json!({"job_id":id}))
            .await
            .unwrap();
        assert_eq!(result["stdout_eof"], true, "{result}");
        assert_eq!(result["stderr"], "", "{result}");
        assert_eq!(
            std::path::Path::new(result["stdout"].as_str().unwrap().trim())
                .canonicalize()
                .unwrap(),
            root.join("nested").canonicalize().unwrap()
        );
        shell.shutdown().await;
        std::fs::remove_dir_all(base).unwrap();
    }

    #[tokio::test]
    async fn large_output_keeps_the_full_artifact_after_releasing_the_live_tail() {
        let shell = Shell::new();
        let id = py(&shell, "import sys; sys.stdout.buffer.write(b'x'*100000)").await;
        // wait_ms is an observation window, not a guarantee of command completion.
        // Stop at the terminal job state; never poll a failed artifact until it passes.
        let mut finished = Value::Null;
        let observed = timeout(Duration::from_secs(15), async {
            loop {
                finished = shell
                    .call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":250}))
                    .await
                    .unwrap();
                if finished["running"] == false {
                    break;
                }
            }
        })
        .await;
        if observed.is_err() {
            shell.shutdown().await;
            panic!("large-output fixture did not finish; last observation: {finished}");
        }
        assert_eq!(finished["wait_timed_out"], false, "{finished}");
        assert_eq!(finished["exit_code"], 0, "{finished}");
        assert!(finished["error"].is_null(), "{finished}");
        assert!(finished["stdout"]["error"].is_null(), "{finished}");
        assert_eq!(finished["stdout"]["eof"], true, "{finished}");
        let page = shell
            .call("ssmcp.exec.read", json!({"job_id":id}))
            .await
            .unwrap();
        assert_eq!(page["stdout_truncated"], false);
        assert_eq!(page["stdout_cursor"], 16384);
        assert_eq!(page["stdout_eof"], false);
        assert_eq!(page["stdout"], "x".repeat(16384));
        assert_eq!(shell.job(&id).unwrap().state().stdout.bytes.capacity(), 0);
        let artifact = &page["snapshot"]["stdout"]["artifact"];
        assert_eq!(artifact["bytes"], 100000);
        assert_eq!(artifact["complete"], true, "snapshot: {}", page["snapshot"]);
        let store = shell.output.clone();
        let saved = store
            .perform(
                "ssmcp.output.read",
                json!({"id":artifact["id"],"offset":0,"max_bytes":32768}),
            )
            .await
            .unwrap();
        let bytes = STANDARD
            .decode(saved["data_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(bytes, vec![b'x'; 32768]);
        assert!(
            shell
                .call(
                    "ssmcp.exec.read",
                    json!({"job_id":id,"stdout_cursor":100001})
                )
                .await
                .is_err()
        );
        shell.shutdown().await;
    }
    #[tokio::test]
    async fn parallel_commands_finish_with_distinct_streams_and_cancel_is_idempotent() {
        let shell = Shell::new();
        let (a, b) = tokio::join!(
            py(&shell, "import time; time.sleep(.15); print('alpha')"),
            py(&shell, "import time; time.sleep(.15); print('beta')")
        );
        assert_ne!(a, b);
        let (left, right) = tokio::join!(
            shell.call("ssmcp.exec.wait", json!({"job_id":a,"wait_ms":5000})),
            shell.call("ssmcp.exec.wait", json!({"job_id":b,"wait_ms":5000}))
        );
        assert_eq!(left.unwrap()["exit_code"], 0);
        assert_eq!(right.unwrap()["exit_code"], 0);
        assert_eq!(
            shell
                .call("ssmcp.exec.read", json!({"job_id":a}))
                .await
                .unwrap()["stdout"],
            format!("alpha{}", newline())
        );
        assert_eq!(
            shell
                .call("ssmcp.exec.read", json!({"job_id":b}))
                .await
                .unwrap()["stdout"],
            format!("beta{}", newline())
        );
        let slow = py(&shell, "import time; time.sleep(10)").await;
        let one = shell
            .call("ssmcp.exec.cancel", json!({"job_id":slow}))
            .await
            .unwrap();
        let two = shell
            .call("ssmcp.exec.cancel", json!({"job_id":slow}))
            .await
            .unwrap();
        assert_eq!(one["cancelled"], true);
        assert_eq!(two["running"], false);
        assert!(
            shell
                .call("ssmcp.exec.list", json!({"unexpected":true}))
                .await
                .is_err()
        );
        shell.shutdown().await;
        assert!(
            shell
                .call(
                    "ssmcp.exec.start",
                    json!({"command":[python(),"-c","print(1)"]})
                )
                .await
                .is_err()
        );
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn native_signal_and_process_identity_are_explicit_in_status() {
        let shell = Shell::new();
        let id = py(
            &shell,
            "import os,signal; os.kill(os.getpid(),signal.SIGTERM)",
        )
        .await;
        let done = shell
            .call("ssmcp.exec.wait", json!({"job_id":id,"wait_ms":5000}))
            .await
            .unwrap();
        assert_eq!(done["running"], false);
        assert!(done["exit_code"].is_null());
        assert_eq!(done["exit_signal"], libc::SIGTERM);
        assert_eq!(done["pid_role"], PID_ROLE);
        shell.shutdown().await;
    }
}
