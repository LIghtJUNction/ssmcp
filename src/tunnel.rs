mod accounts;
mod auth;
#[cfg(test)]
mod chaos_tests;
mod client;
mod compression;
pub(crate) mod dpop;
mod meter;
#[cfg(test)]
mod mutation_tests;
pub(crate) mod owner_terminal;
mod server;
mod tcp;
mod wire;

use self::wire::{WireStats, WireTap};

pub(crate) use accounts::{Accounts, read_token as read_lan_token};
pub(crate) use auth::Credentials;
#[cfg(target_os = "linux")]
pub(crate) use client::PublisherConflict;
pub(crate) use client::connect_tls;
pub(crate) use client::{Client, client_tls};
pub(crate) use meter::MeterConfig;
pub(crate) use server::{Server, ToolsConfig, inspect_component};
pub(crate) use tcp::configure_tcp_stream;

use self::compression::{Codec, Encoder};
use crate::Result;
use futures_util::{SinkExt, StreamExt};
use std::{env, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{Notify, oneshot},
    time::{Instant, MissedTickBehavior, interval_at, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use tokio_util::bytes::{BufMut, Bytes, BytesMut};

const CHUNK_SIZE: usize = 16 * 1024;
pub(crate) const LARGE_CHUNK_SIZE: usize = 64 * 1024;
const PING_INTERVAL: Duration = Duration::from_secs(15);
const PEER_TIMEOUT: Duration = Duration::from_secs(90);
const IO_TIMEOUT: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_CONNECTIONS: usize = 256;
const START: &str = "ssmcp-connect-v1";
pub(crate) const MCP_ROOT: &str = "/mcp";
pub(crate) const ACCOUNT_IDENTITY_HEADER: &str = "ssmcp-account-identity";
pub(crate) const RELAY_HOST: &str = "ssmcp.internal";
pub(crate) const RELAY_ORIGIN: &str = "http://ssmcp.internal";
const SESSION_HEADER: &str = "x-ssmcp-session";
const PUBLISHER_HEADER: &str = "x-ssmcp-publisher";
const PUBLISHER_ERROR: &str = "x-ssmcp-publisher-error";
pub(crate) const USERS_DIR: &str = "/_users";
pub(crate) const PUBLISHERS_DIR: &str = "/_users/me";

pub(crate) fn websocket_config() -> WebSocketConfig {
    websocket_config_for_chunk(CHUNK_SIZE)
}

pub(crate) fn websocket_config_for_chunk(chunk_size: usize) -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(chunk_size)
        .write_buffer_size(0)
        .max_write_buffer_size(2 * chunk_size)
        .max_frame_size(Some(chunk_size))
        .max_message_size(Some(chunk_size))
}

fn token(name: &str) -> Result<String> {
    let value =
        env::var(name).map_err(|_| format!("set the token in environment variable {name}"))?;
    validate_token(name, &value)?;
    Ok(value)
}

fn validate_token(name: &str, value: &str) -> Result<()> {
    if !(32..=256).contains(&value.len()) || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(format!("{name} must contain a token of 32–256 non-space ASCII bytes").into());
    }
    Ok(())
}

pub(crate) fn endpoint(path: &str) -> String {
    if path == "/" {
        MCP_ROOT.to_owned()
    } else {
        format!("{MCP_ROOT}{path}")
    }
}

pub(crate) async fn bridge<S, T>(socket: WebSocketStream<S>, tcp: T) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: AsyncRead + AsyncWrite + Unpin,
{
    bridge_with_codec(socket, tcp, Codec::Raw).await
}

async fn bridge_with_codec<S, T>(socket: WebSocketStream<S>, tcp: T, codec: Codec) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: AsyncRead + AsyncWrite + Unpin,
{
    bridge_with_stats(socket, tcp, codec, None).await
}

// Leave room for the literal tag before reading. After a flushed send drops
// the frame, reserve reclaims its storage for the next read on this channel.
async fn read_frame<R: AsyncRead + Unpin>(
    read: &mut R,
    buffer: &mut BytesMut,
    compressed: &mut BytesMut,
    encoder: &mut Encoder,
    codec: Codec,
) -> Result<(Bytes, usize)> {
    let chunk_size = codec.chunk_size();
    buffer.clear();
    buffer.reserve(chunk_size);
    if codec.is_lz4() {
        buffer.put_u8(0);
    }
    let count = read.read_buf(&mut buffer.limit(codec.capacity())).await?;
    if count == 0 {
        return Ok((Bytes::new(), 0));
    }
    if codec.is_lz4()
        && let Some(frame) = encoder.compress_bytes(&buffer[1..], compressed)?
    {
        return Ok((frame, count));
    }
    Ok((buffer.split().freeze(), count))
}

async fn bridge_with_stats<S, T>(
    socket: WebSocketStream<S>,
    tcp: T,
    codec: Codec,
    wire: Option<WireTap>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: AsyncRead + AsyncWrite + Unpin,
{
    bridge_with_meter(socket, tcp, codec, wire, None).await
}

pub(crate) type PayloadMeter = std::sync::Arc<dyn Fn(bool, usize) + Send + Sync>;

async fn bridge_with_meter<S, T>(
    socket: WebSocketStream<S>,
    tcp: T,
    codec: Codec,
    wire: Option<WireTap>,
    meter: Option<PayloadMeter>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: AsyncRead + AsyncWrite + Unpin,
{
    let (mut sink, mut stream) = socket.split();
    let (mut read, mut write) = tokio::io::split(tcp);
    let (sent_fin, mut finished_sending) = oneshot::channel();
    let pong_flush = Notify::new();

    // A blocked write in either direction must leave the other direction runnable.
    let outgoing = async {
        let mut sent_fin = Some(sent_fin);
        let mut encoder = Encoder::default();
        let mut buffer = BytesMut::with_capacity(codec.chunk_size());
        let mut compressed = BytesMut::new();
        let mut ping = interval_at(Instant::now() + PING_INTERVAL, PING_INTERVAL);
        ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                frame = read_frame(&mut read, &mut buffer, &mut compressed, &mut encoder, codec), if sent_fin.is_some() => {
                    // An empty frame half-closes TCP while allowing the reply to finish.
                    let (frame, count) = frame?;
                    // Keep the current request's counter across a pending flush.
                    let leg = wire.as_ref().and_then(|tap| tap.leg(true));
                    let payload = frame.len();
                    timeout(WRITE_TIMEOUT, sink.send(Message::binary(frame))).await??;
                    if let Some(meter) = &meter && payload > 0 { meter(true, payload); }
                    if let Some(leg) = leg {
                        leg.record(payload, count);
                    }
                    if count == 0 && let Some(finished) = sent_fin.take() {
                        let _ = finished.send(());
                    }
                }
                _ = pong_flush.notified() => {
                    // Flush tungstenite's queued automatic Pong immediately even when outbound TCP is idle.
                    timeout(WRITE_TIMEOUT, sink.flush()).await??;
                }
                _ = ping.tick() => {
                    timeout(WRITE_TIMEOUT, sink.send(Message::Ping(Default::default()))).await??;
                }
            }
        }
    };

    let incoming = async {
        let mut sent_fin = false;
        let mut received_fin = false;
        let mut scratch = Vec::new();
        while !(sent_fin && received_fin) {
            tokio::select! {
                finished = &mut finished_sending, if !sent_fin => {
                    finished?;
                    sent_fin = true;
                }
                frame = timeout(PEER_TIMEOUT, stream.next()) => {
                    match frame?.transpose()? {
                        Some(Message::Binary(bytes)) if !received_fin => {
                            if bytes.is_empty() {
                                write.shutdown().await?;
                                received_fin = true;
                            } else {
                                if let Some(meter) = &meter { meter(false, bytes.len()); }
                                let data = codec.decode_with_limit(&bytes, &mut scratch, codec.capacity())?;
                                if let Some(leg) = wire.as_ref().and_then(|tap| tap.leg(false)) {
                                    leg.record(bytes.len(), data.len());
                                }
                                timeout(WRITE_TIMEOUT, write.write_all(data)).await??;
                            }
                        }
                        Some(Message::Ping(_)) => pong_flush.notify_one(),
                        Some(Message::Pong(_)) => {},
                        Some(Message::Close(_)) | None => return Ok(()),
                        _ => return Err("unexpected tunnel frame".into()),
                    }
                }
            }
        }
        Ok(())
    };

    tokio::select! {
        result = outgoing => result,
        result = incoming => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;
    use tokio_tungstenite::tungstenite::protocol::Role;

    #[tokio::test]
    async fn outbound_frames_match_the_worker_codec_and_reuse_literal_storage() {
        let mut seed = 9_u32;
        let noise: Vec<u8> = (0..CHUNK_SIZE)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 24) as u8
            })
            .collect();
        for codec in [Codec::Raw, Codec::Lz4] {
            let mut buffer = BytesMut::with_capacity(CHUNK_SIZE);
            let mut compressed = BytesMut::new();
            let start = buffer.as_ptr();
            let mut encoder = Encoder::default();
            let mut reference = Encoder::default();
            let text = vec![42; codec.capacity()];
            let block = &noise[..codec.capacity()];
            for data in [block, block, &noise[..64], &text, block, &[]] {
                let mut input = data;
                let (frame, count) = read_frame(
                    &mut input,
                    &mut buffer,
                    &mut compressed,
                    &mut encoder,
                    codec,
                )
                .await
                .unwrap();
                assert_eq!(count, data.len());
                assert_eq!(frame, reference.encode(codec, data).unwrap());
                if !data.is_empty() && frame.len() >= count {
                    assert_eq!(frame.as_ptr(), start);
                }
            }
        }
    }

    #[tokio::test]
    async fn publisher_meter_counts_compressed_payload_both_directions() {
        use std::sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        };
        for codec in [Codec::Raw, Codec::Lz4] {
            let up = Arc::new(AtomicU64::new(0));
            let down = Arc::new(AtomicU64::new(0));
            let meter: PayloadMeter = {
                let up = up.clone();
                let down = down.clone();
                Arc::new(move |outgoing, bytes| {
                    (if outgoing { &up } else { &down }).fetch_add(bytes as u64, Ordering::Relaxed);
                })
            };
            let (mut http, tcp) = duplex(8192);
            let (relay, client) = duplex(8192);
            let socket = WebSocketStream::from_raw_socket(relay, Role::Client, None).await;
            let mut peer = WebSocketStream::from_raw_socket(client, Role::Server, None).await;
            let task = tokio::spawn(bridge_with_meter(socket, tcp, codec, None, Some(meter)));
            let data = vec![42; 4096];
            let encoded = Encoder::default().encode(codec, &data).unwrap();
            http.write_all(&data).await.unwrap();
            assert_eq!(
                peer.next().await.unwrap().unwrap(),
                Message::binary(encoded.clone())
            );
            peer.send(Message::binary(encoded.clone())).await.unwrap();
            let mut decoded = vec![0; data.len()];
            http.read_exact(&mut decoded).await.unwrap();
            assert_eq!(decoded, data);
            http.shutdown().await.unwrap();
            assert_eq!(
                peer.next().await.unwrap().unwrap(),
                Message::binary(Vec::new())
            );
            peer.send(Message::binary(Vec::new())).await.unwrap();
            task.await.unwrap().unwrap();
            assert_eq!(up.load(Ordering::Relaxed), encoded.len() as u64);
            assert_eq!(down.load(Ordering::Relaxed), encoded.len() as u64);
        }
    }
    #[tokio::test]
    async fn stalled_local_reader_does_not_block_outbound_tunnel_bytes() {
        let (mut local, tcp) = duplex(64);
        let (wire, peer) = duplex(16 * 1024);
        let channel = WebSocketStream::from_raw_socket(wire, Role::Server, None).await;
        let mut peer = WebSocketStream::from_raw_socket(peer, Role::Client, None).await;
        let task = tokio::spawn(bridge(channel, tcp));

        peer.send(Message::binary(vec![42; 4096])).await.unwrap();
        let mut byte = [0];
        local.read_exact(&mut byte).await.unwrap();
        assert_eq!(byte, [42]);
        // The local receive buffer is full with more inbound bytes still pending.
        local.write_all(b"response").await.unwrap();
        let frame = timeout(Duration::from_secs(1), peer.next())
            .await
            .expect("outbound bytes stalled behind inbound backpressure")
            .unwrap()
            .unwrap();
        assert_eq!(frame, Message::binary(&b"response"[..]));

        let mut rest = vec![0; 4095];
        local.read_exact(&mut rest).await.unwrap();
        assert!(rest.iter().all(|byte| *byte == 42));
        peer.send(Message::binary(Vec::new())).await.unwrap();
        assert_eq!(local.read(&mut byte).await.unwrap(), 0);
        local.shutdown().await.unwrap();
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::binary(Vec::new())
        );
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn bridge_flushes_pong_immediately_when_outbound_is_idle() {
        let (wire, peer) = duplex(CHUNK_SIZE);
        let (mut local, tcp) = duplex(CHUNK_SIZE);
        let channel = WebSocketStream::from_raw_socket(wire, Role::Server, None).await;
        let mut peer = WebSocketStream::from_raw_socket(peer, Role::Client, None).await;
        let task = tokio::spawn(bridge(channel, tcp));

        // Send a Ping while local TCP is completely idle; Pong must arrive well before PING_INTERVAL.
        peer.send(Message::Ping(Bytes::from_static(b"hb")))
            .await
            .unwrap();
        let frame = timeout(Duration::from_secs(1), peer.next())
            .await
            .expect("pong was not flushed promptly while outbound stream was idle")
            .unwrap()
            .unwrap();
        assert_eq!(frame, Message::Pong(Bytes::from_static(b"hb")));

        peer.send(Message::binary(Vec::new())).await.unwrap();
        let mut byte = [0];
        assert_eq!(local.read(&mut byte).await.unwrap(), 0);
        local.shutdown().await.unwrap();
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::binary(Vec::new())
        );
        task.await.unwrap().unwrap();
    }
}
