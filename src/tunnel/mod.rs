mod client;
mod server;

pub(crate) use client::Client;
pub(crate) use server::{AccountConfig, Server};

use crate::Result;
use futures_util::{SinkExt, StreamExt};
use std::{env, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::{Instant, interval_at, sleep, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::WebSocketConfig},
};

const CHUNK_SIZE: usize = 16 * 1024;
const PING_INTERVAL: Duration = Duration::from_secs(15);
const PEER_TIMEOUT: Duration = Duration::from_secs(60);
const IO_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CONNECTIONS: usize = 128;
const START: &str = "ssmcp-connect-v1";
const PORT_HEADER: &str = "x-ssmcp-port";
const SESSION_HEADER: &str = "x-ssmcp-session";

fn websocket_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(CHUNK_SIZE)
        .write_buffer_size(0)
        .max_write_buffer_size(2 * CHUNK_SIZE)
        .max_frame_size(Some(CHUNK_SIZE))
        .max_message_size(Some(CHUNK_SIZE))
}

fn token(name: &str) -> Result<String> {
    let value =
        env::var(name).map_err(|_| format!("set the token in environment variable {name}"))?;
    if !(32..=256).contains(&value.len()) || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(format!("{name} must contain a token of 32–256 non-space ASCII bytes").into());
    }
    Ok(value)
}

async fn bridge<S>(mut socket: WebSocketStream<S>, tcp: TcpStream) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut read, mut write) = tcp.into_split();
    let mut buffer = vec![0; CHUNK_SIZE];
    let mut sent_fin = false;
    let mut received_fin = false;
    let mut ping = interval_at(Instant::now() + PING_INTERVAL, PING_INTERVAL);
    let peer_deadline = sleep(PEER_TIMEOUT);
    tokio::pin!(peer_deadline);

    while !(sent_fin && received_fin) {
        tokio::select! {
            frame = socket.next() => {
                peer_deadline.as_mut().reset(Instant::now() + PEER_TIMEOUT);
                match frame.transpose()? {
                    Some(Message::Binary(bytes)) if !received_fin => {
                        if bytes.is_empty() {
                            write.shutdown().await?;
                            received_fin = true;
                        } else {
                            timeout(IO_TIMEOUT, write.write_all(&bytes)).await??;
                        }
                    }
                    Some(Message::Ping(_)) => timeout(IO_TIMEOUT, socket.flush()).await??,
                    Some(Message::Pong(_)) => {},
                    Some(Message::Close(_)) | None => return Ok(()),
                    _ => return Err("unexpected tunnel frame".into()),
                }
            }
            count = read.read(&mut buffer), if !sent_fin => {
                let count = count?;
                // An empty frame half-closes TCP while allowing the reply to finish.
                sent_fin = count == 0;
                timeout(IO_TIMEOUT, socket.send(Message::binary(buffer[..count].to_vec()))).await??;
            }
            _ = ping.tick() => {
                timeout(IO_TIMEOUT, socket.send(Message::Ping(Default::default()))).await??;
            }
            _ = &mut peer_deadline => return Err("tunnel peer timed out".into()),
        }
    }
    Ok(())
}
