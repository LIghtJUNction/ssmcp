use super::*;
use std::{
    convert::Infallible,
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::sync::Notify;

#[derive(Default)]
struct SlowCall {
    started: Notify,
    release: Notify,
    calls: AtomicUsize,
}

// Only this tool response is delayed. Initialization, notification, and DELETE
// still travel through the real receiver HTTP dispatcher and connection pool.
fn slow_device(relay: &Relay) -> (Device, Arc<SlowCall>) {
    let publisher = Arc::new(Publisher::default());
    let lease = publisher
        .claim(HeaderValue::from_static("slow-alice-tunnel"))
        .unwrap();
    register(relay, "alice", "slow", &publisher);
    let control = Arc::new(SlowCall::default());
    let server_control = control.clone();
    let serving_publisher = publisher.clone();
    let mut receiver = publisher.park().unwrap();
    let driver = tokio::spawn(async move {
        let mut connections = JoinSet::new();
        while let Ok(assignment) = receiver.await {
            while connections.try_join_next().is_some() {}
            let control = server_control.clone();
            connections.spawn(async move {
                let service = hyper::service::service_fn(
                    move |request: hyper::Request<hyper::body::Incoming>| {
                        let control = control.clone();
                        async move {
                            if request.method() == Method::OPTIONS {
                                assert_eq!(request.uri().path(), "/");
                                return Ok::<_, Infallible>((
                                    [(header::CONTENT_TYPE, MOUNT_CATALOG_MEDIA_TYPE)],
                                    json!({"version":2,"filesystem_endpoint":INTERNAL_FILESYSTEM_ENDPOINT,
                                        "entries":[{"path":"/tool/wait","kind":"file","mode":"0555"}]}).to_string(),
                                ).into_response());
                            }
                            // A catalog session may expire after a device comes online.
                            // Forwarding that unknown session to the public root must fail
                            // as a real publisher would, without creating a new session.
                            if request.uri().path() == "/" {
                                assert!(request.headers().contains_key(MCP_SESSION_HEADER));
                                return Ok::<_, Infallible>(StatusCode::NOT_FOUND.into_response());
                            }
                            assert_eq!(request.uri().path(), INTERNAL_FILESYSTEM_ENDPOINT);
                            let known_session = request
                                .headers()
                                .get(MCP_SESSION_HEADER)
                                .is_some_and(|id| id == "slow-session");
                            if request.method() == Method::DELETE {
                                let status = if known_session {
                                    StatusCode::NO_CONTENT
                                } else {
                                    StatusCode::NOT_FOUND
                                };
                                return Ok::<_, Infallible>(status.into_response());
                            }
                            let bytes = to_bytes(Body::new(request.into_body()), SHELL_LIMIT)
                                .await
                                .unwrap();
                            let rpc: Value = serde_json::from_slice(&bytes).unwrap();
                            if rpc["method"] != "initialize" && !known_session {
                                return Ok::<_, Infallible>(StatusCode::NOT_FOUND.into_response());
                            }
                            let response = match rpc["method"].as_str().unwrap() {
                                "initialize" => reply(
                                    Ok(Some(json!({
                                        "jsonrpc": "2.0", "id": rpc["id"], "result": {
                                            "protocolVersion": PROTOCOLS[0], "capabilities": {},
                                            "serverInfo": {"name": "slow-test", "version": "1"}
                                        }
                                    }))),
                                    Some("slow-session".to_owned()),
                                ),
                                "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
                                "tools/call" => {
                                    assert_eq!(
                                        rpc["params"]["arguments"]["command"],
                                        "exec /tool/wait {}"
                                    );
                                    control.calls.fetch_add(1, Ordering::SeqCst);
                                    control.started.notify_one();
                                    control.release.notified().await;
                                    reply(
                                        Ok(Some(json!({"jsonrpc": "2.0", "id": rpc["id"],
                                    "result": output(json!({"finished": true}))}))),
                                        None,
                                    )
                                }
                                other => panic!("unexpected slow-device RPC {other}"),
                            };
                            Ok::<_, Infallible>(response)
                        }
                    },
                );
                hyper::server::conn::http1::Builder::new()
                    .header_read_timeout(None)
                    .serve_connection(hyper_util::rt::TokioIo::new(assignment.stream), service)
                    .await
            });
            receiver = serving_publisher.park().unwrap();
        }
    });
    (
        Device {
            publisher,
            _lease: lease,
            driver,
        },
        control,
    )
}

async fn advance_while_call_is_pending(seconds: u64) {
    assert_eq!(seconds % 30, 0);
    // Advance in steps, allowing scoped renewal and real in-memory HTTP
    // responses to finish between ticks; no wall-clock sleep is involved.
    for _ in 0..seconds / 30 {
        elapse(30).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
    }
}

fn start_call(relay: &Arc<Relay>, id: &HeaderValue) -> JoinHandle<(StatusCode, Value)> {
    let relay = relay.clone();
    let id = id.clone();
    tokio::spawn(
        async move { shell(&relay, "alice", &id, "exec /_users/me/slow/tool/wait {}").await },
    )
}

#[tokio::test(start_paused = true)]
async fn catalog_long_running_qualified_call_stays_live_until_completion() {
    let relay = Arc::new(relay());
    let id = initialize(&relay, "alice", "/").await;
    let (_slow, control) = slow_device(&relay);
    let call = start_call(&relay, &id);
    control.started.notified().await;
    advance_while_call_is_pending(390).await;
    assert!(!call.is_finished());
    control.release.notify_one();
    let result = successful(call.await.unwrap());
    assert_eq!(result["structuredContent"]["finished"], true);
    assert_eq!(control.calls.load(Ordering::SeqCst), 1);
    successful(shell(&relay, "alice", &id, "help").await);
    // Completing the call stops renewal; subsequent genuine idle still expires.
    elapse(301).await;
    assert_eq!(
        shell(&relay, "alice", &id, "help").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test(start_paused = true)]
async fn bound_long_running_qualified_call_preserves_mapping_and_original_state() {
    let relay = Arc::new(relay());
    let _origin = Device::new(&relay, "alice", "default");
    let (_slow, control) = slow_device(&relay);
    let id = initialize(&relay, "alice", "/").await;
    successful(shell(&relay, "alice", &id, "cd /work").await);
    let call = start_call(&relay, &id);
    control.started.notified().await;
    // Cross both the publisher's five-minute and receiver's one-hour limits.
    advance_while_call_is_pending(3690).await;
    assert!(!call.is_finished());
    control.release.notify_one();
    successful(call.await.unwrap());
    assert_eq!(control.calls.load(Ordering::SeqCst), 1);
    let state = successful(shell(&relay, "alice", &id, "pwd").await);
    assert_eq!(state["structuredContent"]["cwd"], "/work");
    let state = successful(shell(&relay, "alice", &id, "cd /").await);
    assert_eq!(state["structuredContent"]["cwd"], "/");
    elapse(301).await;
    assert_eq!(
        shell(&relay, "alice", &id, "help").await.0,
        StatusCode::NOT_FOUND
    );
}
