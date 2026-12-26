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

async fn stateless_shell(
    relay: &Arc<Relay>,
    owner: &str,
    endpoint: &str,
    command: &str,
) -> (StatusCode, Value) {
    let rpc = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "_meta": mcp::metadata("ttl-test"),
            "name": "shell",
            "arguments": {"command": command}
        }
    });
    let request = Request::builder()
        .method(Method::POST)
        .uri(endpoint)
        .header(header::CONTENT_TYPE, "application/json")
        .header(PROTOCOL_HEADER, mcp::MODERN)
        .header(mcp::METHOD, "tools/call")
        .header(mcp::NAME, "shell")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .body(Body::from(rpc.to_string()))
        .expect("valid stateless request");
    let response = relay.forward(owner, request, None).await;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), RESULT_LIMIT).await.unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

#[tokio::test]
async fn stateless_legacy_session_header_is_rejected() {
    let relay = relay();
    let rpc = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "_meta": mcp::metadata("ttl-test"),
            "name": "shell",
            "arguments": {"command": "ls /_users/alice"}
        }
    });
    let request = Request::builder()
        .method(Method::POST)
        .uri("/")
        .header(header::CONTENT_TYPE, "application/json")
        .header(PROTOCOL_HEADER, mcp::MODERN)
        .header(mcp::METHOD, "tools/call")
        .header(mcp::NAME, "shell")
        .header(MCP_SESSION_HEADER, "legacy-session")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .body(Body::from(rpc.to_string()))
        .expect("valid request");
    let response = relay.forward("alice", request, None).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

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
    let commands = json!({"commands":[
        "read /_users/alice/faulty/files/note",
        r#"write {"path":"/_users/alice/faulty/files/note","text":"committed"}"#,
        r#"write {"path":"/_users/alice/faulty/files/later","text":"must not run"}"#
    ]});
    let (status, rpc) = stateless_shell(&relay, "alice", "/", &format!("batch {commands}")).await;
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
        "read /_users/alice/faulty/files/note",
        r#"append {"path":"/_users/alice/faulty/files/note","text":"-lost"}"#,
        r#"write {"path":"/_users/alice/faulty/files/later","text":"must not run"}"#
    ]});
    let (status, rpc) = stateless_shell(&relay, "alice", "/", &format!("batch {commands}")).await;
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
