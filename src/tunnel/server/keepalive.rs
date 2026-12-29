use crate::sync::MutexExt;
use axum::{body::Body, http::header, response::Response};
use hyper::{
    body::{Body as HttpBody, Frame, Incoming, SizeHint},
    client::conn::http1::{self, SendRequest},
};
use hyper_util::rt::TokioIo;
use std::{
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::DuplexStream,
    task::JoinHandle,
    time::{Instant, timeout_at},
};

use super::{ASSIGN_TIMEOUT, WireTap};

const MAX_IDLE_HTTP_CONNECTIONS: usize = 16;
const MAX_IDLE_HTTP_AGE: Duration = Duration::from_secs(50);

// A pool belongs to exactly one Publisher instance, never to a device name or
// an account-wide route. Replacing a publisher cannot inherit its connections.
#[derive(Clone, Default)]
pub(super) struct Pool(Arc<Mutex<Vec<Connection>>>);

pub(super) struct Connection {
    pub(super) sender: SendRequest<Body>,
    pub(super) wire: Option<WireTap>,
    driver: JoinHandle<()>,
    idle_since: Instant,
}

impl Connection {
    pub(super) async fn connect(
        stream: DuplexStream,
        wire: Option<WireTap>,
    ) -> Result<Self, hyper::Error> {
        let (sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
        let driver = tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(Self {
            sender,
            driver,
            wire,
            idle_since: Instant::now(),
        })
    }

    fn is_usable(&self, now: Instant) -> bool {
        !self.sender.is_closed()
            && !self.driver.is_finished()
            && now.saturating_duration_since(self.idle_since) < MAX_IDLE_HTTP_AGE
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // In particular, cancel an unread/failed response instead of leaving a
        // detached HTTP driver holding a tunnel open or reusing its byte stream.
        self.driver.abort();
    }
}

impl Pool {
    pub(super) async fn take(&self) -> Option<Connection> {
        let deadline = Instant::now() + ASSIGN_TIMEOUT;
        loop {
            let mut connection = {
                let now = Instant::now();
                let mut idle = self.0.lock_unpoisoned();
                loop {
                    let candidate = idle.pop()?;
                    if candidate.is_usable(now) {
                        break candidate;
                    }
                }
            };
            // This happens before dispatching the new request. Never retry a
            // request after send_request, because it may have reached the peer.
            match timeout_at(deadline, connection.sender.ready()).await {
                Ok(Ok(())) => return Some(connection),
                Ok(Err(_)) => continue,
                Err(_) => return None,
            }
        }
    }

    fn put(&self, mut connection: Connection) {
        if let Some(wire) = &connection.wire {
            wire.bind(None, false);
        }
        if connection.sender.is_closed() || connection.driver.is_finished() {
            return;
        }
        let now = Instant::now();
        connection.idle_since = now;
        let mut idle = self.0.lock_unpoisoned();
        idle.retain(|entry| entry.is_usable(now));
        if idle.len() < MAX_IDLE_HTTP_CONNECTIONS {
            idle.push(connection);
        }
    }

    pub(super) fn response(
        &self,
        response: hyper::Response<Incoming>,
        connection: Connection,
    ) -> Response {
        let close = response
            .headers()
            .get_all(header::CONNECTION)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .any(|value| value.trim().eq_ignore_ascii_case("close"));
        let (parts, body) = response.into_parts();
        let body = PooledBody {
            body,
            connection: Some(connection),
            pool: (!close).then(|| self.clone()),
        };
        Response::from_parts(parts, Body::new(body))
    }
}

struct PooledBody {
    body: Incoming,
    connection: Option<Connection>,
    pool: Option<Pool>,
}

impl PooledBody {
    fn complete(&mut self) {
        if let Some(connection) = self.connection.take()
            && let Some(pool) = &self.pool
        {
            pool.put(connection);
        }
    }
}

impl HttpBody for PooledBody {
    type Data = <Incoming as HttpBody>::Data;
    type Error = <Incoming as HttpBody>::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let frame = Pin::new(&mut self.body).poll_frame(cx);
        match &frame {
            Poll::Ready(Some(Err(_))) => {
                self.connection.take();
            }
            Poll::Ready(None) => self.complete(),
            Poll::Ready(Some(Ok(_))) if self.body.is_end_stream() => self.complete(),
            _ => {}
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

impl Drop for PooledBody {
    fn drop(&mut self) {
        // Empty responses and callers that stop on the final data frame need
        // not poll one more time for None. An incomplete body is never pooled.
        if self.body.is_end_stream() {
            self.complete();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Codec, Publisher, send_to_publisher};
    use super::*;
    use axum::{body::to_bytes, extract::Request, http::StatusCode};
    use futures_util::StreamExt;
    use hyper::{server::conn::http1, service::service_fn};
    use std::{
        convert::Infallible,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        time::timeout,
    };

    fn peer(
        publisher: &Publisher,
        reply: impl Fn(hyper::Request<Incoming>) -> Response + Send + 'static,
    ) -> JoinHandle<()> {
        peer_with_codec(publisher, Codec::Lz4, reply)
    }

    fn peer_with_codec(
        publisher: &Publisher,
        expected: Codec,
        reply: impl Fn(hyper::Request<Incoming>) -> Response + Send + 'static,
    ) -> JoinHandle<()> {
        let assigned = publisher.park().unwrap();
        tokio::spawn(async move {
            let assignment = assigned.await.unwrap();
            assert_eq!(assignment.codec, expected);
            let stream = assignment.stream;
            let _ = http1::Builder::new()
                .serve_connection(
                    TokioIo::new(stream),
                    service_fn(move |request| {
                        let response = reply(request);
                        async move { Ok::<_, Infallible>(response) }
                    }),
                )
                .await;
        })
    }

    fn request() -> Request {
        Request::post("/mount")
            .header(header::AUTHORIZATION, "Bearer caller-only")
            .header(header::COOKIE, "caller-only=1")
            .header(header::CONNECTION, "close")
            .body(Body::empty())
            .unwrap()
    }

    async fn call(publisher: &Publisher) -> Response {
        timeout(
            Duration::from_secs(1),
            send_to_publisher(publisher, request()),
        )
        .await
        .expect("request waited for an unnecessary new tunnel")
        .unwrap()
    }

    async fn finish(response: Response) -> Vec<u8> {
        to_bytes(response.into_body(), 1024).await.unwrap().to_vec()
    }

    async fn stopped(task: JoinHandle<()>) {
        timeout(Duration::from_secs(1), task)
            .await
            .expect("HTTP driver kept a closed response alive")
            .unwrap();
    }

    #[tokio::test]
    async fn sequential_requests_reuse_one_tunnel_and_strip_caller_credentials() {
        let publisher = Publisher::default();
        let count = Arc::new(AtomicUsize::new(0));
        let requests = count.clone();
        let task = peer(&publisher, move |request| {
            assert!(!request.headers().contains_key(header::AUTHORIZATION));
            assert!(!request.headers().contains_key(header::COOKIE));
            assert!(!request.headers().contains_key(header::CONNECTION));
            requests.fetch_add(1, Ordering::SeqCst);
            Response::new(Body::from("same tunnel"))
        });
        for _ in 0..3 {
            assert_eq!(finish(call(&publisher).await).await, b"same tunnel");
        }
        assert_eq!(count.load(Ordering::SeqCst), 3);
        drop(publisher);
        stopped(task).await;
    }

    #[tokio::test]
    async fn file_bodies_reuse_a_separate_channel_from_control_requests() {
        let publisher = Publisher::default();
        let rpc = peer(&publisher, |_| Response::new(Body::from("rpc")));
        assert_eq!(finish(call(&publisher).await).await, b"rpc");
        let file = peer_with_codec(&publisher, Codec::Lz4, |_| {
            Response::new(Body::from("file"))
        });
        let path = format!("/_/transfer/{}", "a".repeat(32));
        for method in ["PUT", "GET", "DELETE", "HEAD"] {
            let request = Request::builder()
                .method(method)
                .uri(&path)
                .body(Body::empty())
                .unwrap();
            let response = send_to_publisher(&publisher, request).await.unwrap();
            let data = finish(response).await;
            match method {
                "PUT" | "GET" => assert_eq!(data, b"file"),
                "DELETE" => assert_eq!(data, b"rpc"),
                _ => assert!(data.is_empty()),
            }
        }
        assert_eq!(finish(call(&publisher).await).await, b"rpc");
        drop(publisher);
        stopped(file).await;
        stopped(rpc).await;
    }

    #[tokio::test]
    async fn dropping_an_unfinished_response_closes_its_tunnel() {
        let publisher = Publisher::default();
        let task = peer(&publisher, |_| {
            let body =
                futures_util::stream::once(std::future::ready(Ok::<_, std::io::Error>(vec![1u8])))
                    .chain(futures_util::stream::pending());
            Response::new(Body::from_stream(body))
        });
        let response = call(&publisher).await;
        assert!(!response.body().is_end_stream());
        assert!(publisher.http.take().await.is_none());
        drop(response);
        assert!(publisher.http.take().await.is_none());
        stopped(task).await;
    }

    async fn read_headers(stream: &mut DuplexStream) {
        let mut headers = Vec::new();
        while !headers.ends_with(b"\r\n\r\n") {
            let byte = stream.read_u8().await.unwrap();
            headers.push(byte);
            assert!(headers.len() < 4096);
        }
    }

    #[tokio::test]
    async fn a_truncated_response_is_not_reused() {
        let publisher = Publisher::default();
        let assigned = publisher.park().unwrap();
        let task = tokio::spawn(async move {
            let mut stream = assigned.await.unwrap().stream;
            read_headers(&mut stream).await;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nx")
                .await
                .unwrap();
        });
        let response = call(&publisher).await;
        assert!(to_bytes(response.into_body(), 1024).await.is_err());
        assert!(publisher.http.take().await.is_none());
        stopped(task).await;
    }

    #[tokio::test]
    async fn an_accepted_post_is_never_replayed_after_disconnect() {
        let publisher = Publisher::default();
        // park() is a stack: leave a spare tunnel underneath the failing one.
        let mut spare = publisher.park().unwrap();
        let assigned = publisher.park().unwrap();
        let task = tokio::spawn(async move {
            let mut stream = assigned.await.unwrap().stream;
            read_headers(&mut stream).await;
            // The peer may have already performed this POST's side effect.
        });
        let result = timeout(
            Duration::from_secs(1),
            send_to_publisher(&publisher, request()),
        )
        .await
        .unwrap();
        assert_eq!(result.unwrap_err(), StatusCode::BAD_GATEWAY);
        assert!(matches!(
            spare.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        assert!(publisher.http.take().await.is_none());
        stopped(task).await;
    }

    #[tokio::test]
    async fn peers_that_close_connections_still_work() {
        let publisher = Publisher::default();
        for _ in 0..2 {
            let task = peer(&publisher, |_| {
                Response::builder()
                    .header(header::CONNECTION, "keep-alive, Close")
                    .body(Body::from("legacy"))
                    .unwrap()
            });
            assert_eq!(finish(call(&publisher).await).await, b"legacy");
            assert!(publisher.http.take().await.is_none());
            stopped(task).await;
        }
    }

    #[tokio::test]
    async fn idle_pool_is_bounded_and_publishers_never_share_connections() {
        let first = Publisher::default();
        let second = Publisher::default();
        let mut tasks = Vec::new();
        let mut responses = Vec::new();
        for _ in 0..=MAX_IDLE_HTTP_CONNECTIONS {
            tasks.push(peer(&first, |_| Response::new(Body::from("first"))));
            // Keep the response unread so the next request needs another tunnel.
            responses.push(call(&first).await);
        }
        tasks.push(peer(&second, |_| Response::new(Body::from("second"))));
        assert_eq!(finish(call(&second).await).await, b"second");
        for response in responses {
            assert_eq!(finish(response).await, b"first");
        }
        let mut retained = Vec::new();
        for _ in 0..MAX_IDLE_HTTP_CONNECTIONS {
            retained.push(first.http.take().await.unwrap());
        }
        assert!(first.http.take().await.is_none());
        assert_eq!(finish(call(&second).await).await, b"second");
        drop((retained, first, second));
        for task in tasks {
            stopped(task).await;
        }
    }

    #[tokio::test]
    async fn pooled_file_channels_rebind_stats_on_retries_and_untracked_requests() {
        use crate::tunnel::WireStats;
        let publisher = Publisher::default();
        let assigned = publisher.park().unwrap();
        let task = tokio::spawn(async move {
            let assignment = assigned.await.unwrap();
            let tap = assignment.wire.unwrap();
            let mut stream = assignment.stream;
            for (tracked, upload) in [(true, false), (true, false), (false, false), (true, true)] {
                read_headers(&mut stream).await;
                assert!(tap.leg(!upload).is_none());
                let leg = tap.leg(upload);
                assert_eq!(leg.is_some(), tracked);
                if let Some(leg) = leg {
                    leg.record(20, 30);
                }
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                    .await
                    .unwrap();
            }
        });
        let first = WireStats::default();
        let second = WireStats::default();
        let path = format!("/_/transfer/{}", "b".repeat(32));
        for (method, job) in [
            ("GET", Some(&first)),
            ("GET", Some(&first)),
            ("GET", None),
            ("PUT", Some(&second)),
        ] {
            let mut request = Request::builder().method(method).uri(&path);
            if let Some(stats) = job {
                request = request.extension(stats.clone());
            }
            let response = send_to_publisher(&publisher, request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(finish(response).await, b"ok");
        }
        stopped(task).await;
        let a = first.snapshot();
        let b = second.snapshot();
        assert_eq!(a["source"]["payload_bytes"], 40);
        assert_eq!(a["destination"]["payload_bytes"], 0);
        assert_eq!(b["destination"]["payload_bytes"], 20);
        assert_eq!(b["source"]["payload_bytes"], 0);
    }

    #[tokio::test]
    async fn retries_stale_idle_channel_before_start_ack() {
        let publisher = Publisher::default();
        // Park a healthy channel first (popped second, LIFO) and a stale channel second (popped first).
        let healthy = publisher.park_channel().unwrap();
        let stale = publisher.park_channel().unwrap();
        let task = tokio::spawn(async move {
            // Simulate START frame failure on a reset/half-open idle WebSocket: drop without acking.
            let bad = stale.await.unwrap();
            drop(bad);

            let mut good = healthy.await.unwrap();
            let _ = good.started.unwrap().send(true);
            let mut buf = [0u8; 4096];
            let n = good.stream.read(&mut buf).await.unwrap();
            assert!(n > 0);
            good.stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await
                .unwrap();
        });
        let response = send_to_publisher(&publisher, request()).await.unwrap();
        assert_eq!(finish(response).await, b"ok");
        stopped(task).await;
    }

    #[tokio::test(start_paused = true)]
    async fn aged_out_idle_connection_is_evicted_before_reuse() {
        let publisher = Publisher::default();
        let task = peer(&publisher, |_| Response::new(Body::from("fresh")));
        assert_eq!(finish(call(&publisher).await).await, b"fresh");
        tokio::time::advance(MAX_IDLE_HTTP_AGE + Duration::from_secs(1)).await;
        assert!(publisher.http.take().await.is_none());
        stopped(task).await;
    }
}
