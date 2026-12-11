//! Per-job tunnel payload telemetry, independent of quota and progress tracking.
//! Measures the data-carrying direction of each HTTP exchange, including its
//! headers and retries. Control frames, WebSocket framing and TLS are excluded.
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Default, Serialize)]
struct Counters {
    payload_bytes: u64,
    uncompressed_bytes: u64,
    compressed_blocks: u64,
}

#[derive(Clone, Default)]
pub(super) struct Leg(Arc<Mutex<Counters>>);

impl Leg {
    pub(super) fn record(&self, payload: usize, plain: usize) {
        let mut counts = self.0.lock().expect("wire counters poisoned");
        counts.payload_bytes += payload as u64;
        counts.uncompressed_bytes += plain as u64;
        // A compressed block must be strictly smaller than its decoded bytes.
        counts.compressed_blocks += u64::from(payload < plain);
    }

    fn snapshot(&self) -> Counters {
        *self.0.lock().expect("wire counters poisoned")
    }
}

#[derive(Clone, Default)]
pub(super) struct WireStats {
    source: Leg,
    destination: Leg,
}

impl WireStats {
    pub(super) fn snapshot(&self) -> Value {
        json!({
            "source": self.source.snapshot(),
            "destination": self.destination.snapshot(),
        })
    }
}

// The HTTP/1 connection is leased to just one request until its response
// finishes. Rebind on each request, including those unrelated to a job.
#[derive(Clone, Default)]
pub(super) struct WireTap(Arc<Mutex<Option<(bool, Leg)>>>);

impl WireTap {
    pub(super) fn bind(&self, stats: Option<WireStats>, upload: bool) {
        *self.0.lock().expect("wire tap poisoned") = stats.map(|stats| {
            (
                upload,
                if upload {
                    stats.destination
                } else {
                    stats.source
                },
            )
        });
    }

    pub(super) fn leg(&self, outgoing: bool) -> Option<Leg> {
        self.0
            .lock()
            .expect("wire tap poisoned")
            .as_ref()
            .filter(|(upload, _)| *upload == outgoing)
            .map(|(_, leg)| leg.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::{Codec, Encoder, bridge_with_stats};
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    use tokio_tungstenite::{
        WebSocketStream,
        tungstenite::{Message, protocol::Role},
    };

    #[tokio::test]
    async fn file_frames_count_actual_bytes_in_the_data_direction_only() {
        for codec in [Codec::Raw, Codec::Lz4] {
            let stats = WireStats::default();
            let tap = WireTap::default();
            let (mut http, tcp) = duplex(8192);
            let (relay, client) = duplex(8192);
            let socket = WebSocketStream::from_raw_socket(relay, Role::Server, None).await;
            let mut peer = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
            let task = tokio::spawn(bridge_with_stats(socket, tcp, codec, Some(tap.clone())));
            let data = vec![42; 4096];
            let encoded = Encoder::default().encode(codec, &data).unwrap();
            let mut decoded = vec![0; data.len()];
            for upload in [false, true] {
                tap.bind(Some(stats.clone()), upload);
                // Both directions carry data but only the chosen leg is attributed.
                http.write_all(&data).await.unwrap();
                let frame = peer.next().await.unwrap().unwrap();
                assert_eq!(frame, Message::binary(encoded.clone()));
                peer.send(Message::binary(encoded.clone())).await.unwrap();
                http.read_exact(&mut decoded).await.unwrap();
                assert_eq!(decoded, data);
            }
            http.shutdown().await.unwrap();
            assert_eq!(
                peer.next().await.unwrap().unwrap(),
                Message::binary(Vec::new())
            );
            peer.send(Message::binary(Vec::new())).await.unwrap();
            task.await.unwrap().unwrap();
            let expected = json!({
                "payload_bytes": encoded.len(),
                "uncompressed_bytes": data.len(),
                "compressed_blocks": u64::from(codec == Codec::Lz4),
            });
            let report = stats.snapshot();
            assert_eq!(report["source"], expected);
            assert_eq!(report["destination"], expected);
        }
    }
}
