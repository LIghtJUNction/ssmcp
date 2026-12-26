//! Exercise the receiver dispatch path with the real publisher filesystem service.
//! No sockets, credentials, wall-clock waits, or external processes are needed.

use super::*;
use crate::{
    config::{Mount, Mounts},
    proxy::PublisherProxy,
};
use std::time::Duration;
use tokio::{
    task::{JoinHandle, JoinSet},
    time::{Instant, advance},
};

fn relay() -> Arc<Relay> {
    Arc::new(Relay {
        credentials: super::super::Credentials::OAuth(ring::hmac::Key::new(
            ring::hmac::HMAC_SHA256,
            b"legacy-session-activity-test",
        )),
        meter: None,
        native_owner_terminal: false,
        public_url: "https://receiver.test".into(),
        accounts: Default::default(),
        publishers_changed: Default::default(),
        root_sessions: Default::default(),
        root_scopes: Default::default(),
        empty_meta: crate::proxy::Proxy::empty_meta(),
        access_sessions: Default::default(),
        mailboxes: Default::default(),
        transfers: crate::tunnel::server::transfer::Transfers::default(),
        networks: crate::tunnel::server::network::Networks::default(),
        tools: std::sync::Arc::new(crate::tunnel::server::tools::ToolRegistry::default()),
    })
}

struct Device {
    publisher: Arc<Publisher>,
    _lease: super::super::Lease,
    driver: JoinHandle<()>,
}

impl Device {
    fn new(relay: &Relay, owner: &str, name: &str) -> Self {
        let publisher = Arc::new(Publisher::default());
        let lease = publisher
            .claim(HeaderValue::from_str(&format!("fixture-{owner}-{name}")).unwrap())
            .unwrap();
        register(relay, owner, name, &publisher);
        let proxy = PublisherProxy::new(Mounts::from([
            ("/".to_owned(), Mount::Directory),
            ("/work".to_owned(), Mount::Directory),
        ]));
        let mut receiver = publisher.park().unwrap();
        let serving_publisher = publisher.clone();
        let driver = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            while let Ok(assignment) = receiver.await {
                while connections.try_join_next().is_some() {}
                connections.spawn(proxy.clone().serve(assignment.stream));
                receiver = serving_publisher.park().unwrap();
            }
        });
        Self {
            publisher,
            _lease: lease,
            driver,
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // Dropping the driver's JoinSet aborts every serving connection too.
        self.driver.abort();
    }
}

fn register(relay: &Relay, owner: &str, name: &str, publisher: &Arc<Publisher>) {
    relay
        .accounts
        .lock()
        .unwrap()
        .entry(owner.to_owned())
        .or_default()
        .insert(name.to_owned(), Arc::downgrade(publisher));
    relay.publishers_changed.notify_waiters();
}

async fn initialize(relay: &Arc<Relay>, owner: &str, endpoint: &str) -> HeaderValue {
    let response = relay
        .forward(
            owner,
            device_request(
                endpoint,
                Method::POST,
                None,
                Some(&json!({
                    "jsonrpc": "2.0", "id": 1, "method": "initialize",
                    "params": {"protocolVersion": PROTOCOLS[0], "capabilities": {},
                        "clientInfo": {"name": "activity-test", "version": "1"}}
                })),
            ),
            None,
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let id = response.headers()[MCP_SESSION_HEADER].clone();
    to_bytes(response.into_body(), RESULT_LIMIT).await.unwrap();
    id
}

async fn shell_at(
    relay: &Arc<Relay>,
    owner: &str,
    endpoint: &str,
    id: &HeaderValue,
    command: &str,
) -> (StatusCode, Value) {
    let rpc = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": {"name": "shell", "arguments": {"command": command}}});
    let response = relay
        .forward(
            owner,
            device_request(endpoint, Method::POST, Some(id), Some(&rpc)),
            None,
        )
        .await;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), RESULT_LIMIT).await.unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

async fn shell(
    relay: &Arc<Relay>,
    owner: &str,
    id: &HeaderValue,
    command: &str,
) -> (StatusCode, Value) {
    shell_at(relay, owner, "/", id, command).await
}

fn successful(response: (StatusCode, Value)) -> Value {
    assert_eq!(response.0, StatusCode::OK, "{}", response.1);
    assert_ne!(response.1["result"]["isError"], true, "{}", response.1);
    response.1["result"].clone()
}

async fn elapse(seconds: u64) {
    advance(Duration::from_secs(seconds)).await;
    tokio::task::yield_now().await;
}

#[tokio::test(start_paused = true)]
async fn catalog_qualified_activity_renews_then_idle_expires() {
    let relay = relay();
    let id = initialize(&relay, "alice", "/").await;
    tokio::task::yield_now().await;
    for seconds in [240, 30, 290] {
        elapse(seconds).await;
        let result = successful(shell(&relay, "alice", &id, "ls /_users/me").await);
        assert_eq!(result["structuredContent"]["path"], "/_users/me");
    }
    elapse(301).await;
    assert_eq!(
        shell(&relay, "alice", &id, "ls /_users/me").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test(start_paused = true)]
async fn catalog_wrong_owner_does_not_renew_or_revive() {
    let relay = relay();
    let id = initialize(&relay, "alice", "/").await;
    elapse(240).await;
    assert_eq!(
        shell(&relay, "bob", &id, "ls /_users/me").await.0,
        StatusCode::NOT_FOUND
    );
    elapse(61).await;
    assert_eq!(
        shell(&relay, "alice", &id, "ls /_users/me").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test(start_paused = true)]
async fn catalog_wrong_endpoint_does_not_renew() {
    let relay = relay();
    let id = initialize(&relay, "alice", "/").await;
    elapse(240).await;
    assert_eq!(
        shell_at(&relay, "alice", "/_users/me", &id, "help").await.0,
        StatusCode::NOT_FOUND
    );
    elapse(61).await;
    assert_eq!(
        shell(&relay, "alice", &id, "ls /_users/me").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test(start_paused = true)]
async fn chroot_blocks_receiver_qualified_dispatch_and_saved_private_contexts() {
    let relay = relay();
    let _origin = Device::new(&relay, "alice", "default");
    let _other = Device::new(&relay, "alice", "other");
    let id = initialize(&relay, "alice", "/").await;
    let private = successful(shell(&relay, "alice", &id, "cd /_users/me/other/work").await);
    let context = private["structuredContent"]["context"].as_str().unwrap();
    successful(shell(&relay, "alice", &id, "chroot /work").await);
    for command in [
        "ls /_users/me".to_owned(),
        "ls /_users/me/other/work".to_owned(),
        "stat /_users/me/default".to_owned(),
        format!("resume {context} ls /"),
        "net help".to_owned(),
        "download {\"path\":\"/_users/me/other/work\"}".to_owned(),
    ] {
        let (status, result) = shell(&relay, "alice", &id, &command).await;
        assert_eq!(status, StatusCode::OK, "{command}");
        assert_eq!(result["result"]["isError"], true, "{command}: {result}");
    }
    let location = successful(shell(&relay, "alice", &id, "pwd").await);
    assert_eq!(
        location["structuredContent"],
        json!({"root":"/work","cwd":"/"})
    );
}

#[tokio::test(start_paused = true)]
async fn borrowed_root_scope_updates_the_original_without_rebinding_the_caller() {
    let relay = relay();
    let _origin = Device::new(&relay, "alice", "default");
    let _other = Device::new(&relay, "alice", "other");
    let a = initialize(&relay, "alice", "/").await;
    let b = initialize(&relay, "alice", "/").await;
    // A no-op cd at a fresh root does not allocate a saved context. Navigate
    // first, then return to root so both contexts exercise the same scope.
    successful(shell(&relay, "alice", &a, "cd /work").await);
    successful(shell(&relay, "alice", &b, "cd /work").await);
    let saved_a = successful(shell(&relay, "alice", &a, "cd /").await);
    let saved_b = successful(shell(&relay, "alice", &b, "cd /").await);
    let context_a = saved_a["structuredContent"]["context"].as_str().unwrap();
    let context_b = saved_b["structuredContent"]["context"].as_str().unwrap();
    let resume_a = format!("resume {context_b} pwd");
    let resume_b = format!("resume {context_a} pwd");
    let (first, second) = timeout(Duration::from_secs(5), async {
        tokio::join!(
            shell(&relay, "alice", &a, &resume_a),
            shell(&relay, "alice", &b, &resume_b)
        )
    })
    .await
    .expect("mutual resume must not deadlock");
    successful(first);
    successful(second);

    successful(
        shell(
            &relay,
            "alice",
            &b,
            &format!("resume {context_a} chroot /work"),
        )
        .await,
    );
    let location = successful(shell(&relay, "alice", &a, "pwd").await);
    assert_eq!(location["structuredContent"]["root"], "/work");
    let (_, denied) = shell(&relay, "alice", &a, "ls /_users/me/other/work").await;
    assert_eq!(denied["result"]["isError"], true);
    let (_, denied) = shell(&relay, "alice", &a, &format!("resume {context_b} ls /")).await;
    assert_eq!(denied["result"]["isError"], true);
    let location = successful(shell(&relay, "alice", &b, "pwd").await);
    assert_eq!(location["structuredContent"]["root"], "/");
    successful(shell(&relay, "alice", &b, "ls /_users/me/other/work").await);
}

#[tokio::test(start_paused = true)]
async fn bound_qualified_activity_preserves_original_shell_state() {
    let relay = relay();
    let _origin = Device::new(&relay, "alice", "default");
    let _other = Device::new(&relay, "alice", "other");
    let id = initialize(&relay, "alice", "/").await;
    let original_id = relay.root_sessions.lock().unwrap()[&("alice".to_owned(), id.clone())]
        .upstream_id
        .clone();
    let state = successful(shell(&relay, "alice", &id, "cd /work").await);
    assert_eq!(state["structuredContent"]["cwd"], "/work");
    // An origin ping at 240s alone is insufficient: the request at 270s
    // must renew too, or the valid request at 560s sees an expired origin.
    for seconds in [240, 30, 290] {
        elapse(seconds).await;
        let result = successful(shell(&relay, "alice", &id, "cd /_users/me/other/work").await);
        assert!(
            result["structuredContent"]["context"]
                .as_str()
                .unwrap()
                .starts_with("other:")
        );
    }
    let state = successful(shell(&relay, "alice", &id, "pwd").await);
    assert_eq!(state["structuredContent"]["cwd"], "/work");
    let state = successful(shell(&relay, "alice", &id, "cd /").await);
    assert_eq!(state["structuredContent"]["cwd"], "/");
    assert_eq!(
        relay.root_sessions.lock().unwrap()[&("alice".to_owned(), id.clone())].upstream_id,
        original_id
    );
    elapse(301).await;
    // A qualified command can still address another device while the old
    // origin has expired, but a failed ping must not silently recreate it.
    successful(shell(&relay, "alice", &id, "ls /_users/me").await);
    assert_eq!(
        shell(&relay, "alice", &id, "help").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test(start_paused = true)]
async fn bound_wrong_owner_does_not_renew_origin() {
    let relay = relay();
    let _origin = Device::new(&relay, "alice", "default");
    let id = initialize(&relay, "alice", "/").await;
    elapse(240).await;
    assert_eq!(
        shell(&relay, "bob", &id, "ls /_users/me").await.0,
        StatusCode::NOT_FOUND
    );
    elapse(61).await;
    assert_eq!(
        shell(&relay, "alice", &id, "help").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test(start_paused = true)]
async fn bound_receiver_mapping_still_expires_without_activity() {
    let relay = relay();
    let _origin = Device::new(&relay, "alice", "default");
    let id = initialize(&relay, "alice", "/").await;
    elapse(3601).await;
    assert_eq!(
        shell(&relay, "alice", &id, "ls /_users/me").await.0,
        StatusCode::NOT_FOUND
    );
    assert!(
        !relay
            .root_sessions
            .lock()
            .unwrap()
            .contains_key(&("alice".to_owned(), id))
    );
}

#[tokio::test(start_paused = true)]
async fn offline_bound_origin_does_not_delay_another_device() {
    let relay = relay();
    let origin = Device::new(&relay, "alice", "default");
    let _other = Device::new(&relay, "alice", "other");
    let id = initialize(&relay, "alice", "/").await;
    drop(origin);
    elapse(310).await;
    let before = Instant::now();
    successful(shell(&relay, "alice", &id, "cd /_users/me/other/work").await);
    assert!(before.elapsed() < ASSIGN_TIMEOUT);
}

#[tokio::test(start_paused = true)]
async fn unresponsive_origin_ping_is_bounded_for_another_device() {
    let relay = relay();
    let origin = Device::new(&relay, "alice", "default");
    let _other = Device::new(&relay, "alice", "other");
    let id = initialize(&relay, "alice", "/").await;
    let tunnel = origin.publisher.tunnel().unwrap();
    drop(origin);
    // A connected original tunnel accepts the HTTP stream but never responds.
    let stalled = Arc::new(Publisher::default());
    let _lease = stalled.claim(tunnel).unwrap();
    let held_channel = stalled.park().unwrap();
    register(&relay, "alice", "default", &stalled);
    let before = Instant::now();
    successful(shell(&relay, "alice", &id, "cd /_users/me/other/work").await);
    assert_eq!(before.elapsed(), ASSIGN_TIMEOUT);
    // A real origin ping was sent; the timeout did not rebind the root.
    assert!(held_channel.await.is_ok());
    assert!(
        relay
            .root_sessions
            .lock()
            .unwrap()
            .contains_key(&("alice".to_owned(), id))
    );
}

mod long;

// Use the actual publisher native filesystem for the write. Only its HTTP
// response is fault-injected after the file has committed.
#[tokio::test]
async fn batch_records_unknown_post_write_receipt_and_stops_real_relay_dispatch() {
    use crate::config::native::NativeMount;
    use hyper::service::service_fn;
    use hyper_util::rt::TokioIo;
    let relay = relay();
    let _default = Device::new(&relay, "alice", "default");
    let scratch = crate::config::native::tests::Scratch::new();
    std::fs::write(scratch.0.join("note"), "initial").unwrap();
    std::fs::write(scratch.0.join("later"), "unchanged").unwrap();
    let proxy = PublisherProxy::new(Mounts::from([
        ("/".to_owned(), Mount::Directory),
        (
            "/files".to_owned(),
            Mount::Native(Arc::new(
                NativeMount::open(&scratch.0, true, false).unwrap(),
            )),
        ),
    ]));
    let publisher = Arc::new(Publisher::default());
    let _lease = publisher
        .claim(HeaderValue::from_static("fixture-faulty-publisher"))
        .unwrap();
    register(&relay, "alice", "faulty", &publisher);
    let mut receiver = publisher.park().unwrap();
    let serving = publisher.clone();
    let (shutdown, mut shutdown_requested) = tokio::sync::oneshot::channel::<()>();
    let driver = tokio::spawn(async move {
        let mut connections = JoinSet::new();
        loop {
            let assignment = tokio::select! {
                _ = &mut shutdown_requested => break,
                assignment = &mut receiver => match assignment {
                    Ok(assignment) => assignment,
                    Err(_) => break,
                },
            };
            while connections.try_join_next().is_some() {}
            let proxy = proxy.clone();
            connections.spawn(async move {
                let service = service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                    let proxy = proxy.clone();
                    async move {
                        let response = if request.method() == Method::OPTIONS {
                            Response::builder().header(header::CONTENT_TYPE, MOUNT_CATALOG_MEDIA_TYPE)
                                .body(Body::from(json!({"version":2,"filesystem_endpoint":INTERNAL_FILESYSTEM_ENDPOINT,"protocolVersions":[mcp::MODERN]}).to_string())).unwrap()
                        } else {
                            let bytes = to_bytes(Body::new(request.into_body()), SHELL_LIMIT).await.unwrap();
                            let rpc: Value = serde_json::from_slice(&bytes).unwrap();
                            let command = rpc["params"]["arguments"]["command"].as_str().unwrap();
                            let result = proxy.filesystem(command).await.unwrap();
                            if command.starts_with("append ") {
                                assert_ne!(result["isError"], true);
                                // A real post-commit body-stream failure, not a
                                // pre-dispatch denial. Appending twice is observable.
                                let stream = futures_util::stream::iter([Err::<Bytes, _>(std::io::Error::other("injected lost receipt"))]);
                                Response::new(Body::from_stream(stream))
                            } else if command.starts_with("write ") {
                                // A committed valid write followed by invalid JSON-RPC identity.
                                assert_ne!(result["isError"], true);
                                Response::new(Body::from(json!({"jsonrpc":"2.0","id":"wrong-id","result":{"resultType":"complete","structuredContent":{"unexpected":true}}}).to_string()))
                            } else {
                                mcp::success(&rpc, result)
                            }
                        };
                        Ok::<_, std::convert::Infallible>(response)
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(assignment.stream), service).await;
            });
            receiver = serving.park().unwrap();
        }
        // Abort AND join every connection before returning; on Windows a
        // still-live NativeMount directory handle prevents Scratch cleanup.
        connections.shutdown().await;
    });
    let session = initialize(&relay, "alice", "/").await;
    let commands = json!({"commands":[
        "read /_users/me/faulty/files/note",
        r#"write {"path":"/_users/me/faulty/files/note","text":"committed"}"#,
        r#"write {"path":"/_users/me/faulty/files/later","text":"must not run"}"#
    ]});
    let (status, rpc) = shell(&relay, "alice", &session, &format!("batch {commands}")).await;
    assert_eq!(status, StatusCode::OK, "{rpc}");
    assert_eq!(rpc["result"]["isError"], true, "{rpc}");
    let data = &rpc["result"]["structuredContent"];
    assert_eq!(data["attempted"], 2, "{rpc}");
    assert_eq!(data["remaining"], 1, "{rpc}");
    assert_eq!(
        data["results"][0]["result"]["structuredContent"]["text"],
        "initial"
    );
    assert_eq!(
        data["results"][1]["result"]["structuredContent"]["operation_outcome"],
        "unknown_inspect_before_retry"
    );
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("note")).unwrap(),
        "committed"
    );
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("later")).unwrap(),
        "unchanged"
    );
    let commands = json!({"commands":[
        "read /_users/me/faulty/files/note",
        r#"append {"path":"/_users/me/faulty/files/note","text":"-lost"}"#,
        r#"write {"path":"/_users/me/faulty/files/later","text":"must not run"}"#
    ]});
    let (status, rpc) = shell(&relay, "alice", &session, &format!("batch {commands}")).await;
    // Wait until the fixture driver and all connection tasks release their
    // native mount handles before the scratch directory is removed.
    shutdown.send(()).unwrap();
    driver.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{rpc}");
    assert_eq!(rpc["result"]["isError"], true, "{rpc}");
    let data = &rpc["result"]["structuredContent"];
    assert_eq!(data["attempted"], 2, "{rpc}");
    assert_eq!(data["remaining"], 1, "{rpc}");
    assert_eq!(
        data["results"][0]["result"]["structuredContent"]["text"],
        "committed"
    );
    assert_eq!(
        data["results"][1]["result"]["structuredContent"]["operation_outcome"],
        "unknown_inspect_before_retry"
    );
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("note")).unwrap(),
        "committed-lost"
    );
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("later")).unwrap(),
        "unchanged"
    );
}
