//! Expose a command-based MCP server through a scoped Streamable HTTP session.

use std::{
    collections::{HashMap, hash_map::Entry},
    convert::Infallible,
    process::Stdio as Pipe,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    body::to_bytes,
    extract::Request,
    http::{Method, StatusCode},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures_util::{StreamExt, stream};
use serde_json::Value;
use tokio::{
    io::AsyncWriteExt,
    process::{ChildStdin, Command},
    sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, interval, timeout},
};
use tokio_util::codec::{FramedRead, LinesCodec};

use super::mcp::{new_id, reply, request_id, session_id};
use crate::{
    Result,
    config::{Mount, Mounts, Stdio},
};

const SESSION_LIMIT: usize = 64;
const EVENT_LIMIT: usize = 64;
const MESSAGE_LIMIT: usize = 8 * 1024 * 1024;
const IDLE_TIMEOUT: Duration = Duration::from_mins(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct Sessions {
    entries: Mutex<HashMap<String, Arc<Session>>>,
    permits: Arc<Semaphore>,
}

impl Sessions {
    pub(super) fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            permits: Arc::new(Semaphore::new(SESSION_LIMIT)),
        }
    }

    pub(super) async fn forward(&self, config: &Stdio, request: Request) -> Response {
        let path = request.uri().path().to_owned();
        let method = request.method().clone();
        let id = match session_id(request.headers()) {
            Ok(id) => id,
            Err(status) => return status.into_response(),
        };
        let session = match &id {
            Some(id) => match self.get(id, &path, config) {
                Some(session) => Some(session),
                None => return StatusCode::NOT_FOUND.into_response(),
            },
            None => None,
        };

        match (method, session) {
            (Method::GET, Some(session)) => session.events(),
            (Method::DELETE, Some(session)) => {
                if let Some(id) = id {
                    self.entries
                        .lock()
                        .expect("session registry poisoned")
                        .remove(&id);
                }
                session.stop();
                StatusCode::NO_CONTENT.into_response()
            }
            (Method::POST, session) => {
                let Ok(body) = to_bytes(request.into_body(), MESSAGE_LIMIT).await else {
                    return StatusCode::BAD_REQUEST.into_response();
                };
                let Ok(message) = serde_json::from_slice::<Value>(&body) else {
                    return StatusCode::BAD_REQUEST.into_response();
                };
                let Ok(rpc_id) = request_id(&message) else {
                    return StatusCode::BAD_REQUEST.into_response();
                };
                match session {
                    Some(session) => reply(session.send(message, rpc_id).await, None),
                    None if rpc_id.is_some()
                        && matches!(
                            message["method"].as_str(),
                            Some("initialize" | "server/discover")
                        ) =>
                    {
                        self.start(config, path, message, rpc_id).await
                    }
                    None => StatusCode::BAD_REQUEST.into_response(),
                }
            }
            _ => StatusCode::BAD_REQUEST.into_response(),
        }
    }

    pub(super) fn retain_mounts(&self, mounts: &Mounts) {
        self.entries
            .lock()
            .expect("session registry poisoned")
            .retain(|_, session| {
                !session.closed()
                    && matches!(
                        mounts.get(&session.path).and_then(|mount| mount.resolve().ok()),
                        Some(Mount::Stdio(config)) if config == &session.config
                    )
            });
    }

    fn get(&self, id: &str, path: &str, config: &Stdio) -> Option<Arc<Session>> {
        let mut entries = self.entries.lock().expect("session registry poisoned");
        entries.retain(|_, session| !session.closed());
        entries
            .get(id)
            .filter(|session| session.path == path && &session.config == config)
            .cloned()
    }

    async fn start(
        &self,
        config: &Stdio,
        path: String,
        message: Value,
        rpc_id: Option<String>,
    ) -> Response {
        let Ok(permit) = self.permits.clone().try_acquire_owned() else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        let Ok(id) = new_id() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let session = match Session::spawn(config, path, permit, IDLE_TIMEOUT) {
            Ok(session) => Arc::new(session),
            Err(error) => {
                eprintln!("ssmcp: cannot start stdio resource: {error}");
                return StatusCode::BAD_GATEWAY.into_response();
            }
        };
        let probe = message["method"] == "server/discover";
        let deadline = if probe {
            Duration::from_secs(5)
        } else {
            INITIALIZE_TIMEOUT
        };
        let result = timeout(deadline, session.send(message, rpc_id))
            .await
            .unwrap_or(Err(StatusCode::GATEWAY_TIMEOUT));
        // Private handle to the child process. Reuse the same pipes if a
        // pre-initialize probe is rejected. No session header goes on stdio.
        if matches!(&result, Ok(Some(response)) if probe || response.get("result").is_some()) {
            let mut entries = self.entries.lock().expect("session registry poisoned");
            entries.retain(|_, session| !session.closed());
            entries.insert(id.clone(), session);
            reply(result, Some(id))
        } else {
            reply(result, None)
        }
    }
}

type Pending = HashMap<String, Option<oneshot::Sender<Value>>>;

struct Shared {
    pending: Mutex<Pending>,
    closed: AtomicBool,
    activity: Mutex<Instant>,
}

impl Shared {
    fn touch(&self) {
        *self.activity.lock().expect("session activity poisoned") = Instant::now();
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.pending
            .lock()
            .expect("pending requests poisoned")
            .clear();
    }
}

struct PendingReply<'a> {
    shared: &'a Shared,
    id: String,
}

impl Drop for PendingReply<'_> {
    fn drop(&mut self) {
        self.shared
            .pending
            .lock()
            .expect("pending requests poisoned")
            .remove(&self.id);
    }
}

struct PendingWrite<'a>(Option<&'a Session>);

impl Drop for PendingWrite<'_> {
    fn drop(&mut self) {
        // A cancelled write may have left half a JSON-RPC message in the pipe.
        if let Some(session) = self.0 {
            session.stop();
        }
    }
}

struct Session {
    path: String,
    config: Stdio,
    input: AsyncMutex<ChildStdin>,
    events: Arc<AsyncMutex<mpsc::Receiver<Value>>>,
    shared: Arc<Shared>,
    reader: JoinHandle<()>,
}

impl Session {
    fn spawn(
        config: &Stdio,
        path: String,
        permit: OwnedSemaphorePermit,
        idle_timeout: Duration,
    ) -> Result<Self> {
        let mut command = Command::new(&config.command);
        #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
        crate::client::android::shell::prepare(&mut command, false)?;
        command
            .args(&config.args)
            .envs(&config.env)
            .current_dir(&config.cwd)
            .stdin(Pipe::piped())
            .stdout(Pipe::piped())
            .stderr(Pipe::inherit())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn()?;
        #[cfg(unix)]
        let group = super::cli::ProcessGroup(child.id());
        let input = AsyncMutex::new(child.stdin.take().ok_or("missing stdio input")?);
        let output = child.stdout.take().ok_or("missing stdio output")?;
        let (sender, receiver) = mpsc::channel(EVENT_LIMIT);
        let events = Arc::new(AsyncMutex::new(receiver));
        let shared = Arc::new(Shared {
            pending: Mutex::new(Pending::new()),
            closed: AtomicBool::new(false),
            activity: Mutex::new(Instant::now()),
        });
        let reader = tokio::spawn({
            let shared = shared.clone();
            async move {
                let _permit = permit;
                let mut output =
                    FramedRead::new(output, LinesCodec::new_with_max_length(MESSAGE_LIMIT));
                let mut idle = interval(idle_timeout.min(Duration::from_secs(30)));
                loop {
                    tokio::select! {
                        line = output.next() => {
                            let Some(Ok(line)) = line else { break };
                            let Ok(message) = serde_json::from_str::<Value>(&line) else { break };
                            if message["jsonrpc"] != "2.0" { break; }
                            if message["method"].is_string() {
                                if sender.try_send(message).is_err() { break; }
                            } else if let Some(id) = message.get("id") {
                                let response = shared.pending.lock().expect("pending requests poisoned")
                                    .get_mut(&id.to_string()).and_then(Option::take);
                                if let Some(response) = response {
                                    let _ = response.send(message);
                                }
                            }
                        }
                        _ = idle.tick() => {
                            let expired = shared.activity.lock().expect("session activity poisoned").elapsed() >= idle_timeout;
                            if expired && shared.pending.lock().expect("pending requests poisoned").is_empty()
                            {
                                break;
                            }
                        }
                    }
                }
                shared.close();
                #[cfg(unix)]
                drop(group);
                let _ = child.kill().await;
            }
        });
        Ok(Self {
            path,
            config: config.clone(),
            input,
            events,
            shared,
            reader,
        })
    }

    fn closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }

    fn stop(&self) {
        self.shared.close();
        self.reader.abort();
    }

    async fn send(
        &self,
        message: Value,
        id: Option<String>,
    ) -> std::result::Result<Option<Value>, StatusCode> {
        let reply = if let Some(id) = id {
            let (sender, receiver) = oneshot::channel();
            let mut pending = self
                .shared
                .pending
                .lock()
                .expect("pending requests poisoned");
            if self.closed() {
                return Err(StatusCode::NOT_FOUND);
            }
            match pending.entry(id.clone()) {
                Entry::Occupied(_) => return Err(StatusCode::BAD_REQUEST),
                Entry::Vacant(entry) => entry.insert(Some(sender)),
            };
            Some((
                PendingReply {
                    shared: &self.shared,
                    id,
                },
                receiver,
            ))
        } else {
            None
        };
        let is_activity = message["method"] != "ping";
        let mut bytes = serde_json::to_vec(&message).map_err(|_| StatusCode::BAD_REQUEST)?;
        bytes.push(b'\n');
        if is_activity {
            self.shared.touch();
        }
        let written = timeout(WRITE_TIMEOUT, async {
            let mut input = self.input.lock().await;
            let mut write = PendingWrite(Some(self));
            input.write_all(&bytes).await?;
            write.0 = None;
            Ok::<(), std::io::Error>(())
        })
        .await;
        if !matches!(written, Ok(Ok(()))) {
            self.stop();
            return Err(StatusCode::BAD_GATEWAY);
        }
        let result = match reply {
            Some((_guard, response)) => response
                .await
                .map(Some)
                .map_err(|_| StatusCode::BAD_GATEWAY),
            None => Ok(None),
        };
        if is_activity {
            self.shared.touch();
        }
        result
    }

    fn events(&self) -> Response {
        let Ok(receiver) = self.events.clone().try_lock_owned() else {
            return StatusCode::CONFLICT.into_response();
        };
        let stream = stream::unfold(receiver, |mut receiver| async move {
            let message = receiver.recv().await?;
            Some((
                Ok::<_, Infallible>(Event::default().data(message.to_string())),
                receiver,
            ))
        });
        Sse::new(stream)
            .keep_alive(KeepAlive::default())
            .into_response()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn idle_stdio_stops_with_an_open_event_stream() {
        let permits = Arc::new(Semaphore::new(1));
        let session = Session::spawn(
            &Stdio {
                command: "cat".into(),
                args: Vec::new(),
                env: Default::default(),
                cwd: std::env::current_dir().unwrap(),
            },
            "/unused".into(),
            permits.clone().try_acquire_owned().unwrap(),
            Duration::from_millis(50),
        )
        .unwrap();
        let mut events = session.events.clone().try_lock_owned().unwrap();
        timeout(Duration::from_secs(2), async {
            assert!(events.recv().await.is_none());
            let _ = permits.acquire().await.unwrap();
        })
        .await
        .expect("idle child exited with an event stream still open");
        assert!(session.closed());
    }
}
