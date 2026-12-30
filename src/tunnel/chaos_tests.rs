//! Chaos, weak-network, packet-loss, blackhole, and reconnect-storm tests for
//! the SSMCP tunnel transport and HTTP/1.1 keepalive pool.

use super::{
    CHUNK_SIZE, PEER_TIMEOUT, bridge, bridge_with_codec,
    compression::Codec,
    server::{Publisher, send_to_publisher},
};
use axum::{body::Body, extract::Request, http::StatusCode, response::Response};
use futures_util::{SinkExt, StreamExt};
use hyper::{body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use ring::digest;
use std::{
    convert::Infallible,
    io,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf, duplex},
    time::{Sleep, sleep, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::Role},
};
use tokio_util::bytes::Bytes;

/// Deterministic xorshift64 PRNG so chaos tests are 100% reproducible in CI.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, min: usize, max_inclusive: usize) -> usize {
        min + (self.next_u64() as usize % (max_inclusive - min + 1))
    }

    fn fill_bytes(&mut self, out: &mut [u8]) {
        for chunk in out.chunks_mut(8) {
            let v = self.next_u64().to_le_bytes();
            chunk.copy_from_slice(&v[..chunk.len()]);
        }
    }
}

/// Fault-injecting AsyncRead/AsyncWrite wrapper simulating weak networks:
/// micro-fragmentation, asymmetric write jitter, silent blackhole packet drop,
/// and abrupt mid-stream TCP RST.
struct ChaosStream<S> {
    inner: S,
    rng: Rng,
    max_chunk: Option<usize>,
    max_write_jitter_ms: u64,
    blackhole: Arc<AtomicBool>,
    reset_after_bytes: Option<usize>,
    bytes_written: usize,
    pending_delay: Option<Pin<Box<Sleep>>>,
}

impl<S> ChaosStream<S> {
    fn weak_network(inner: S, seed: u64, max_chunk: usize, max_write_jitter_ms: u64) -> Self {
        Self {
            inner,
            rng: Rng::new(seed),
            max_chunk: Some(max_chunk.max(1)),
            max_write_jitter_ms,
            blackhole: Arc::new(AtomicBool::new(false)),
            reset_after_bytes: None,
            bytes_written: 0,
            pending_delay: None,
        }
    }

    fn with_blackhole(inner: S, blackhole: Arc<AtomicBool>) -> Self {
        Self {
            inner,
            rng: Rng::new(7),
            max_chunk: None,
            max_write_jitter_ms: 0,
            blackhole,
            reset_after_bytes: None,
            bytes_written: 0,
            pending_delay: None,
        }
    }

    fn with_reset_after(inner: S, reset_after_bytes: usize) -> Self {
        Self {
            inner,
            rng: Rng::new(13),
            max_chunk: Some(257),
            max_write_jitter_ms: 0,
            blackhole: Arc::new(AtomicBool::new(false)),
            reset_after_bytes: Some(reset_after_bytes),
            bytes_written: 0,
            pending_delay: None,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for ChaosStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.blackhole.load(Ordering::Acquire) {
            // Silent 100% packet drop: never wakes with data, simulating NAT blackhole.
            return Poll::Pending;
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for ChaosStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.blackhole.load(Ordering::Acquire) {
            // Pretend packets went into the wire while peer never receives them.
            return Poll::Ready(Ok(buf.len()));
        }
        if let Some(limit) = self.reset_after_bytes
            && self.bytes_written >= limit
        {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "injected TCP RST mid-stream",
            )));
        }
        if let Some(delay) = self.pending_delay.as_mut() {
            match delay.as_mut().poll(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(()) => self.pending_delay = None,
            }
        } else if self.max_write_jitter_ms > 0 && self.rng.next_u64() % 5 == 0 {
            let ms = self.rng.next_u64() % (self.max_write_jitter_ms + 1);
            if ms > 0 {
                let mut delay = Box::pin(sleep(Duration::from_millis(ms)));
                if delay.as_mut().poll(cx).is_pending() {
                    self.pending_delay = Some(delay);
                    return Poll::Pending;
                }
            }
        }
        let slice = if let Some(max_chunk) = self.max_chunk {
            let cap = self.rng.range(1, max_chunk).min(buf.len());
            &buf[..cap]
        } else {
            buf
        };
        let poll = Pin::new(&mut self.inner).poll_write(cx, slice);
        if let Poll::Ready(Ok(n)) = poll {
            self.bytes_written = self.bytes_written.saturating_add(n);
        }
        poll
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.blackhole.load(Ordering::Acquire) {
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.blackhole.load(Ordering::Acquire) {
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[tokio::test]
async fn weak_network_high_jitter_and_tiny_fragments_preserve_integrity() {
    let mut rng = Rng::new(0x554d_4350);
    let mut client_to_server = vec![0u8; 96 * 1024];
    let mut server_to_client = vec![0u8; 96 * 1024];
    rng.fill_bytes(&mut client_to_server);
    rng.fill_bytes(&mut server_to_client);
    // Mix compressible runs with random bytes to stress LZ4 literal + compressed frames.
    for byte in &mut client_to_server[16 * 1024..48 * 1024] {
        *byte = b'A';
    }
    for byte in &mut server_to_client[32 * 1024..64 * 1024] {
        *byte = b'Z';
    }

    let expected_c2s = digest::digest(&digest::SHA256, &client_to_server);
    let expected_s2c = digest::digest(&digest::SHA256, &server_to_client);

    for codec in [Codec::Raw, Codec::Lz4] {
        let (wire_a, wire_b) = duplex(CHUNK_SIZE);
        let chaos_a = ChaosStream::weak_network(wire_a, 101, 19, 2);
        let chaos_b = ChaosStream::weak_network(wire_b, 202, 23, 2);

        let ws_a = WebSocketStream::from_raw_socket(chaos_a, Role::Server, None).await;
        let ws_b = WebSocketStream::from_raw_socket(chaos_b, Role::Client, None).await;

        let (app_a, tcp_a) = duplex(CHUNK_SIZE);
        let (app_b, tcp_b) = duplex(CHUNK_SIZE);

        let bridge_a = tokio::spawn(bridge_with_codec(ws_a, tcp_a, codec));
        let bridge_b = tokio::spawn(bridge_with_codec(ws_b, tcp_b, codec));

        let c2s = client_to_server.clone();
        let s2c = server_to_client.clone();

        let (mut read_a, mut write_a) = tokio::io::split(app_a);
        let (mut read_b, mut write_b) = tokio::io::split(app_b);

        let send_a = tokio::spawn(async move {
            write_a.write_all(&c2s).await.unwrap();
            write_a.shutdown().await.unwrap();
        });
        let send_b = tokio::spawn(async move {
            write_b.write_all(&s2c).await.unwrap();
            write_b.shutdown().await.unwrap();
        });
        let recv_b = tokio::spawn(async move {
            let mut out = Vec::new();
            read_b.read_to_end(&mut out).await.unwrap();
            out
        });
        let recv_a = tokio::spawn(async move {
            let mut out = Vec::new();
            read_a.read_to_end(&mut out).await.unwrap();
            out
        });

        timeout(Duration::from_secs(60), async {
            send_a.await.unwrap();
            send_b.await.unwrap();
            let got_b = recv_b.await.unwrap();
            let got_a = recv_a.await.unwrap();
            assert_eq!(
                digest::digest(&digest::SHA256, &got_b).as_ref(),
                expected_c2s.as_ref()
            );
            assert_eq!(
                digest::digest(&digest::SHA256, &got_a).as_ref(),
                expected_s2c.as_ref()
            );
            for result in [bridge_a.await.unwrap(), bridge_b.await.unwrap()] {
                if let Err(err) = result {
                    let msg = err.to_string();
                    assert!(
                        msg.contains("ResetWithoutClosingHandshake")
                            || msg.contains("ConnectionReset"),
                        "unexpected bridge teardown error: {msg}"
                    );
                }
            }
        })
        .await
        .expect("weak-network bidirectional transfer timed out");
    }
}

#[tokio::test(start_paused = true)]
async fn silent_blackhole_packet_loss_triggers_peer_timeout_cleanly() {
    let blackhole = Arc::new(AtomicBool::new(false));
    let (wire, _peer) = duplex(CHUNK_SIZE);
    let chaos_wire = ChaosStream::with_blackhole(wire, blackhole.clone());
    let (_local, tcp) = duplex(CHUNK_SIZE);

    let ws = WebSocketStream::from_raw_socket(chaos_wire, Role::Server, None).await;
    // Flip on 100% silent packet drop (NAT blackhole, no FIN/RST).
    blackhole.store(true, Ordering::Release);

    let mut task = tokio::spawn(bridge(ws, tcp));
    // Let bridge poll and arm its PEER_TIMEOUT timer before advancing virtual time.
    tokio::task::yield_now().await;

    // Advance virtual clock just past PEER_TIMEOUT (90s); bridge must exit with timeout error.
    tokio::time::advance(PEER_TIMEOUT + Duration::from_secs(2)).await;
    let outcome = timeout(Duration::from_secs(2), &mut task)
        .await
        .expect("bridge hung forever under silent blackhole")
        .expect("bridge task panicked");
    assert!(
        outcome.is_err(),
        "silent blackhole must terminate bridge with timeout error"
    );
}

#[tokio::test]
async fn sudden_tcp_reset_mid_transfer_terminates_cleanly_without_hang() {
    let (wire_a, wire_b) = duplex(CHUNK_SIZE);
    // Inject TCP RST after 4 KiB written on the wire.
    let reset_a = ChaosStream::with_reset_after(wire_a, 4096);
    let ws_a = WebSocketStream::from_raw_socket(reset_a, Role::Server, None).await;
    let ws_b = WebSocketStream::from_raw_socket(wire_b, Role::Client, None).await;

    let (mut app_a, tcp_a) = duplex(CHUNK_SIZE);
    let (mut app_b, tcp_b) = duplex(CHUNK_SIZE);

    let bridge_a = tokio::spawn(bridge_with_codec(ws_a, tcp_a, Codec::Lz4));
    let bridge_b = tokio::spawn(bridge_with_codec(ws_b, tcp_b, Codec::Lz4));

    let mut rng = Rng::new(0xfeed_face);
    let mut payload = vec![0u8; 64 * 1024];
    rng.fill_bytes(&mut payload);
    let writer = tokio::spawn(async move {
        let _ = app_a.write_all(&payload).await;
    });
    let reader = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = app_b.read_to_end(&mut buf).await;
    });

    timeout(Duration::from_secs(5), async {
        let res_a = bridge_a.await.expect("bridge_a panicked");
        assert!(res_a.is_err(), "RST must surface as bridge error");
        let _ = bridge_b.await.expect("bridge_b panicked");
        let _ = writer.await;
        let _ = reader.await;
    })
    .await
    .expect("sudden TCP RST caused a hang");
}

#[tokio::test]
async fn repeated_pings_under_idle_outbound_flush_every_pong_promptly() {
    let (wire, peer) = duplex(CHUNK_SIZE);
    let (mut local, tcp) = duplex(CHUNK_SIZE);
    let ws = WebSocketStream::from_raw_socket(wire, Role::Server, None).await;
    let mut peer = WebSocketStream::from_raw_socket(peer, Role::Client, None).await;
    let task = tokio::spawn(bridge(ws, tcp));

    for seq in 0u8..12 {
        let tag = Bytes::from(vec![b'p', seq]);
        peer.send(Message::Ping(tag.clone())).await.unwrap();
        let frame = timeout(Duration::from_secs(1), peer.next())
            .await
            .expect("pong stalled under repeated pings")
            .unwrap()
            .unwrap();
        assert_eq!(frame, Message::Pong(tag));
    }

    peer.send(Message::binary(Vec::new())).await.unwrap();
    let mut b = [0u8; 1];
    assert_eq!(local.read(&mut b).await.unwrap(), 0);
    local.shutdown().await.unwrap();
    assert_eq!(
        peer.next().await.unwrap().unwrap(),
        Message::binary(Vec::new())
    );
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn reconnect_storm_evicts_stale_channels_and_serves_all_requests() {
    let publisher = Publisher::default();
    let served = Arc::new(AtomicUsize::new(0));

    for wave in 0..16usize {
        // Park 1 healthy channel underneath 2 stale/dead channels (LIFO stack).
        let healthy = publisher.park_channel().unwrap();
        let stale_1 = publisher.park_channel().unwrap();
        let stale_2 = publisher.park_channel().unwrap();

        let served_clone = served.clone();
        let peer_task = tokio::spawn(async move {
            // Simulate 2 half-open idle channels failing before START ack.
            let bad1 = stale_2.await.unwrap();
            drop(bad1);
            let bad2 = stale_1.await.unwrap();
            drop(bad2);

            let good = healthy.await.unwrap();
            let _ = good.started.unwrap().send(true);
            let count = served_clone.clone();
            let _ = http1::Builder::new()
                .serve_connection(
                    TokioIo::new(good.stream),
                    service_fn(move |_req: hyper::Request<Incoming>| {
                        let count = count.clone();
                        async move {
                            count.fetch_add(1, Ordering::SeqCst);
                            Ok::<_, Infallible>(
                                Response::builder()
                                    .header("connection", "close")
                                    .body(Body::from(format!("wave-{wave}")))
                                    .unwrap(),
                            )
                        }
                    }),
                )
                .await;
        });

        let req = Request::post("/mount").body(Body::empty()).unwrap();
        let resp = timeout(Duration::from_secs(2), send_to_publisher(&publisher, req))
            .await
            .expect("reconnect wave timed out")
            .expect("stale channels should transparently fail over to healthy channel");
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(body.as_ref(), format!("wave-{wave}").as_bytes());
        peer_task.await.unwrap();
    }

    assert_eq!(served.load(Ordering::SeqCst), 16);
}
