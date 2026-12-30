//! Publisher connection registry, ownership leases, and idle channel pool.

use std::{
    sync::{Arc, Mutex, OnceLock, atomic::AtomicBool},
    time::Duration,
};

use axum::http::HeaderValue;
use tokio::{
    io::{DuplexStream, duplex},
    sync::{Notify, oneshot},
};

use super::{keepalive, owner_terminal};
use crate::{
    Result,
    sync::MutexExt,
    tunnel::{Codec, WireTap},
};

const MAX_IDLE_CHANNELS_PER_PUBLISHER: usize = 32;
pub(super) const ASSIGN_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct Assignment {
    pub(crate) stream: DuplexStream,
    pub(super) codec: Codec,
    pub(super) wire: Option<WireTap>,
    pub(crate) started: Option<oneshot::Sender<bool>>,
}

#[derive(Default)]
pub(crate) struct Publisher {
    pub(super) streaming: AtomicBool,
    pub(super) idle: Mutex<Vec<(oneshot::Sender<Assignment>, bool)>>,
    pub(super) http: keepalive::Pool,
    // A connection's framing is fixed at START. Never reuse a file channel for RPC.
    pub(super) transfers: keepalive::Pool,
    available: Notify,
    owner: Mutex<Option<(HeaderValue, usize)>>,
    pub(super) owner_terminal: OnceLock<Option<HeaderValue>>,
    pub(super) terminal_meter_grant: Mutex<Option<owner_terminal::MeterPublisher>>,
}

pub(super) struct Lease(pub(super) Arc<Publisher>);

impl Drop for Lease {
    fn drop(&mut self) {
        let mut owner = self.0.owner.lock_unpoisoned();
        if let Some((_, channels)) = owner.as_mut() {
            *channels -= 1;
        }
    }
}

impl Publisher {
    pub(super) fn connected(&self) -> bool {
        self.owner
            .lock_unpoisoned()
            .as_ref()
            .is_some_and(|(_, channels)| *channels > 0)
    }

    pub(super) fn tunnel(&self) -> Option<HeaderValue> {
        self.owner
            .lock_unpoisoned()
            .as_ref()
            .map(|(id, _)| id.clone())
    }

    pub(super) fn accepts(&self, session: &HeaderValue) -> bool {
        self.owner
            .lock_unpoisoned()
            .as_ref()
            .is_none_or(|(current, _)| current == session)
    }

    pub(super) fn claim(self: &Arc<Self>, session: HeaderValue) -> Option<Lease> {
        let mut owner = self.owner.lock_unpoisoned();
        match owner.as_mut() {
            None => *owner = Some((session, 1)),
            Some((current, channels)) if *current == session => *channels += 1,
            Some(_) => return None,
        }
        Some(Lease(self.clone()))
    }

    #[cfg(test)]
    pub(super) fn park(&self) -> Result<oneshot::Receiver<Assignment>> {
        self.park_with_ack(false)
    }

    pub(crate) fn park_channel(&self) -> Result<oneshot::Receiver<Assignment>> {
        self.park_with_ack(true)
    }

    fn park_with_ack(&self, confirm_start: bool) -> Result<oneshot::Receiver<Assignment>> {
        let (send, receive) = oneshot::channel();
        let mut idle = self.idle.lock_unpoisoned();
        idle.retain(|(sender, _)| !sender.is_closed());
        if idle.len() >= MAX_IDLE_CHANNELS_PER_PUBLISHER {
            return Err("idle tunnel pool full".into());
        }
        idle.push((send, confirm_start));
        self.available.notify_one();
        Ok(receive)
    }

    pub(super) async fn give(&self, codec: Codec, wire: Option<WireTap>) -> Option<DuplexStream> {
        let deadline = tokio::time::Instant::now() + ASSIGN_TIMEOUT;
        loop {
            let next = self.idle.lock_unpoisoned().pop();
            if let Some((next, confirm_start)) = next {
                let (local, remote) = duplex(codec.capacity());
                let (started_tx, started_rx) = if confirm_start {
                    let (tx, rx) = oneshot::channel();
                    (Some(tx), Some(rx))
                } else {
                    (None, None)
                };
                let assignment = Assignment {
                    stream: remote,
                    codec,
                    wire: wire.clone(),
                    started: started_tx,
                };
                if next.send(assignment).is_err() {
                    continue;
                }
                match started_rx {
                    None => return Some(local),
                    Some(rx) => match tokio::time::timeout_at(deadline, rx).await {
                        Ok(Ok(true)) => return Some(local),
                        Ok(Ok(false)) | Ok(Err(_)) => continue,
                        Err(_) => return None,
                    },
                }
            } else if tokio::time::timeout_at(deadline, self.available.notified())
                .await
                .is_err()
            {
                return None;
            }
        }
    }
}
