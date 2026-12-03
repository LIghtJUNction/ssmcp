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
    http::{HeaderMap, Method, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures_util::{StreamExt, stream};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::Value;
use tokio::{
    io::AsyncWriteExt,
    process::{ChildStdin, Command},
    sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, interval, timeout},
};
use tokio_util::codec::{FramedRead, LinesCodec};

use crate::{Result, config::Stdio};

const SESSION_HEADER: &str = "mcp-session-id";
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
            Some(id) => match self.get(id, &path) {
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
                    None if rpc_id.is_some() && message["method"] == "initialize" => {
                        self.start(config, path, message, rpc_id).await
                    }
                    None => StatusCode::BAD_REQUEST.into_response(),
                }
            }
            _ => StatusCode::BAD_REQUEST.into_response(),
        }
    }

    fn get(&self, id: &str, path: &str) -> Option<Arc<Session>> {
        let mut entries = self.entries.lock().expect("session registry poisoned");
        entries.retain(|_, session| !session.closed());
        entries
            .get(id)
            .filter(|session| session.path == path)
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
        let session = match Session::spawn(config, path, permit) {
            Ok(session) => Arc::new(session),
            Err(error) => {
                eprintln!("ssmcp: cannot start stdio resource: {error}");
                return StatusCode::BAD_GATEWAY.into_response();
            }
        };
        let result = timeout(INITIALIZE_TIMEOUT, session.send(message, rpc_id))
            .await
            .unwrap_or(Err(StatusCode::GATEWAY_TIMEOUT));
        if matches!(&result, Ok(Some(response)) if response.get("result").is_some()) {
            let mut entries = self.entries.lock().expect("session registry poisoned");
            entries.retain(|_, session| !session.closed());
            entries.insert(id.clone(), session);
            reply(result, Some(id))
        } else {
            reply(result, None)
        }
    }
}

fn session_id(headers: &HeaderMap) -> std::result::Result<Option<String>, StatusCode> {
    let mut values = headers.get_all(SESSION_HEADER).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    let id = value.to_str().map_err(|_| StatusCode::BAD_REQUEST)?;
    if id.is_empty() || values.next().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(Some(id.to_owned()))
}

fn new_id() -> Result<String> {
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "cannot generate session id")?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn request_id(message: &Value) -> std::result::Result<Option<String>, StatusCode> {
    if message["jsonrpc"] != "2.0" {
        return Err(StatusCode::BAD_REQUEST);
    }
    let id = message.get("id");
    if id.is_some_and(|id| !(id.is_string() || id.is_i64() || id.is_u64())) {
        return Err(StatusCode::BAD_REQUEST);
    }
    if message["method"].is_string() {
        Ok(id.map(Value::to_string))
    } else if id.is_some() && (message.get("result").is_some() || message.get("error").is_some()) {
        Ok(None)
    } else {
        Err(StatusCode::BAD_REQUEST)
    }
}

fn reply(result: std::result::Result<Option<Value>, StatusCode>, id: Option<String>) -> Response {
    match result {
        Ok(Some(message)) => {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::CONTENT_TYPE,
                "application/json".parse().expect("valid MIME type"),
            );
            if let Some(id) = id {
                headers.insert(SESSION_HEADER, id.parse().expect("hex session id"));
            }
            (headers, message.to_string()).into_response()
        }
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(status) => status.into_response(),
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
    input: AsyncMutex<ChildStdin>,
    events: Arc<AsyncMutex<mpsc::Receiver<Value>>>,
    shared: Arc<Shared>,
    reader: JoinHandle<()>,
}

impl Session {
    fn spawn(config: &Stdio, path: String, permit: OwnedSemaphorePermit) -> Result<Self> {
        let mut child = Command::new(&config.command)
            .args(&config.args)
            .envs(&config.env)
            .current_dir(&config.cwd)
            .stdin(Pipe::piped())
            .stdout(Pipe::piped())
            .stderr(Pipe::inherit())
            .kill_on_drop(true)
            .spawn()?;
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
            let events = events.clone();
            async move {
                let _permit = permit;
                let mut output =
                    FramedRead::new(output, LinesCodec::new_with_max_length(MESSAGE_LIMIT));
                let mut idle = interval(Duration::from_secs(30));
                loop {
                    tokio::select! {
                        line = output.next() => {
                            let Some(Ok(line)) = line else { break };
                            let Ok(message) = serde_json::from_str::<Value>(&line) else { break };
                            if message["jsonrpc"] != "2.0" { break; }
                            shared.touch();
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
                            let expired = shared.activity.lock().expect("session activity poisoned").elapsed() >= IDLE_TIMEOUT;
                            if expired && events.try_lock().is_ok()
                                && shared.pending.lock().expect("pending requests poisoned").is_empty()
                            {
                                break;
                            }
                        }
                    }
                }
                shared.close();
                let _ = child.kill().await;
            }
        });
        Ok(Self {
            path,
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
        let mut bytes = serde_json::to_vec(&message).map_err(|_| StatusCode::BAD_REQUEST)?;
        bytes.push(b'\n');
        self.shared.touch();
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
        match reply {
            Some((_guard, response)) => response
                .await
                .map(Some)
                .map_err(|_| StatusCode::BAD_GATEWAY),
            None => Ok(None),
        }
    }

    fn events(&self) -> Response {
        let Ok(receiver) = self.events.clone().try_lock_owned() else {
            return StatusCode::CONFLICT.into_response();
        };
        self.shared.touch();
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
