//! Count application bytes, enforce a shared quota and retain TCP half-close.
use super::{CHUNK, Grant};
use std::{
    io,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::Semaphore,
    time::{Instant, sleep_until},
};
use tokio_util::sync::CancellationToken;

pub(crate) struct Usage {
    pub(crate) sent: AtomicU64,
    pub(crate) received: AtomicU64,
    remaining: Mutex<u64>,
    last: AtomicU64,
    started: Instant,
    pub(crate) expires: Instant,
    pub(crate) idle_secs: u64,
    pub(crate) cancel: CancellationToken,
    pub(crate) permits: Arc<Semaphore>,
    maximum_connections: usize,
}
impl Usage {
    pub(crate) fn new(g: &Grant) -> Arc<Self> {
        let now = Instant::now();
        Arc::new(Self {
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
            remaining: Mutex::new(g.max_bytes),
            last: AtomicU64::new(0),
            started: now,
            expires: now + std::time::Duration::from_secs(g.ttl_secs),
            idle_secs: g.idle_secs,
            cancel: CancellationToken::new(),
            permits: Arc::new(Semaphore::new(g.max_connections)),
            maximum_connections: g.max_connections,
        })
    }
    pub(crate) fn touch(&self) {
        self.last
            .store(self.started.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
    pub(crate) fn live(&self) -> bool {
        !self.cancel.is_cancelled() && Instant::now() < self.expires
    }
    pub(crate) fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({"sent_bytes":self.sent.load(Ordering::Relaxed),"received_bytes":self.received.load(Ordering::Relaxed),
            "remaining_bytes":*self.remaining.lock().expect("network quota"),"expires_in":self.expires.saturating_duration_since(Instant::now()).as_secs(),
            "active":self.live(),"active_connections":self.maximum_connections-self.permits.available_permits()})
    }
    pub(crate) async fn ended(&self) {
        loop {
            let idle = self.started
                + std::time::Duration::from_millis(self.last.load(Ordering::Relaxed))
                + std::time::Duration::from_secs(self.idle_secs);
            tokio::select! { _=self.cancel.cancelled()=>return, _=sleep_until(idle.min(self.expires))=>{} }
            let latest = self.started
                + std::time::Duration::from_millis(self.last.load(Ordering::Relaxed))
                + std::time::Duration::from_secs(self.idle_secs);
            if Instant::now() >= self.expires || Instant::now() >= latest {
                self.cancel.cancel();
                return;
            }
        }
    }
    fn allowance(&self, remaining: u64, wanted: usize) -> io::Result<usize> {
        if !self.live() {
            return Err(io::Error::other("network lease closed or expired"));
        }
        if remaining == 0 {
            self.cancel.cancel();
            return Err(io::Error::other("network byte quota exhausted"));
        }
        Ok(remaining.min(wanted as u64) as usize)
    }
}
pub(crate) struct Metered<T> {
    pub(crate) inner: T,
    pub(crate) usage: Arc<Usage>,
}
impl<T: AsyncRead + Unpin> AsyncRead for Metered<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        // Poll is nonblocking. Hold the shared budget only for this poll, and
        // charge accepted bytes; Pending never reserves another stream's quota.
        let mut remaining = this.usage.remaining.lock().expect("network quota");
        let allowed = match this.usage.allowance(*remaining, buf.remaining().min(CHUNK)) {
            Ok(n) => n,
            Err(e) => return Poll::Ready(Err(e)),
        };
        let mut limited = buf.take(allowed);
        let result = Pin::new(&mut this.inner).poll_read(cx, &mut limited);
        let n = limited.filled().len();
        // SAFETY: limited borrows this buffer's unfilled region, and its filled
        // length includes only bytes initialized by the underlying AsyncRead.
        unsafe {
            buf.assume_init(n);
        }
        buf.advance(n);
        *remaining -= n as u64;
        if n > 0 {
            this.usage.received.fetch_add(n as u64, Ordering::Relaxed);
            this.usage.touch();
        }
        result
    }
}
impl<T: AsyncWrite + Unpin> AsyncWrite for Metered<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if bytes.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut remaining = this.usage.remaining.lock().expect("network quota");
        let allowed = match this.usage.allowance(*remaining, bytes.len().min(CHUNK)) {
            Ok(n) => n,
            Err(e) => return Poll::Ready(Err(e)),
        };
        let result = Pin::new(&mut this.inner).poll_write(cx, &bytes[..allowed]);
        let n = match &result {
            Poll::Ready(Ok(n)) => *n,
            _ => 0,
        };
        *remaining -= n as u64;
        if n > 0 {
            this.usage.sent.fetch_add(n as u64, Ordering::Relaxed);
            this.usage.touch();
        }
        result
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}
