//! Lightweight asynchronous event notification hub and SSRF-safe HMAC-signed
//! webhook primitives complementing `wait_event`'s short-window polling.

#![allow(dead_code)]

use crate::sync::MutexExt;
use ring::hmac;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    net::IpAddr,
    sync::Mutex,
};
use tokio::sync::broadcast;
use url::Url;

const MAX_TOPICS: usize = 256;
const MAX_HISTORY_PER_TOPIC: usize = 32;
const BROADCAST_CAPACITY: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct EventNotification {
    pub(crate) event_id: String,
    pub(crate) topic: String,
    pub(crate) status: String,
    pub(crate) device: Option<String>,
    pub(crate) summary: String,
    pub(crate) timestamp_ms: u64,
}

/// Validate a webhook URL with strict SSRF defenses: HTTPS-only, no credentials,
/// and no loopback, private, link-local, or unspecified IP literals.
pub(crate) fn validate_webhook_url(raw: &str) -> Result<Url, &'static str> {
    let url = Url::parse(raw).map_err(|_| "invalid webhook URL")?;
    if url.scheme() != "https" {
        return Err("webhook URL must use https://");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("webhook URL must not contain embedded credentials");
    }
    let host = url.host_str().ok_or("webhook URL missing host")?;
    if host.eq_ignore_ascii_case("localhost") || host.ends_with(".local") {
        return Err("webhook URL must not target local hosts");
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>()
        && is_disallowed_ip(ip)
    {
        return Err("webhook URL must not target private or loopback IPs");
    }
    Ok(url)
}

fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                // Carrier-grade NAT 100.64.0.0/10
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00 // unique local fc00::/7
                || (v6.segments()[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
        }
    }
}

/// Compute `sha256=<hex>` HMAC signature for outbound webhook delivery.
pub(crate) fn sign_webhook_payload(secret: &str, body: &[u8]) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let tag = hmac::sign(&key, body);
    let mut hex = String::with_capacity(7 + tag.as_ref().len() * 2);
    hex.push_str("sha256=");
    for byte in tag.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

pub(crate) fn verify_webhook_signature(secret: &str, body: &[u8], header_value: &str) -> bool {
    let expected = sign_webhook_payload(secret, body);
    crate::constant_time_eq(expected.as_bytes(), header_value.trim().as_bytes())
}

struct TopicState {
    tx: broadcast::Sender<EventNotification>,
    history: VecDeque<EventNotification>,
}

/// In-memory async event hub for pushing long-running task completions to
/// subscribers without holding active polling loops.
#[derive(Default)]
pub(crate) struct EventHub {
    topics: Mutex<HashMap<String, TopicState>>,
}

impl EventHub {
    pub(crate) fn subscribe(&self, topic: &str) -> broadcast::Receiver<EventNotification> {
        let mut topics = self.topics.lock_unpoisoned();
        if let Some(state) = topics.get(topic) {
            return state.tx.subscribe();
        }
        if topics.len() >= MAX_TOPICS {
            // Evict a topic with zero active subscribers when at capacity.
            if let Some(idle_key) = topics
                .iter()
                .find(|(_, s)| s.tx.receiver_count() == 0)
                .map(|(k, _)| k.clone())
            {
                topics.remove(&idle_key);
            }
        }
        let (tx, rx) = broadcast::channel(BROADCAST_CAPACITY);
        topics.insert(
            topic.to_owned(),
            TopicState {
                tx,
                history: VecDeque::new(),
            },
        );
        rx
    }

    pub(crate) fn publish(&self, event: EventNotification) -> usize {
        let mut topics = self.topics.lock_unpoisoned();
        let entry = topics.entry(event.topic.clone()).or_insert_with(|| {
            let (tx, _) = broadcast::channel(BROADCAST_CAPACITY);
            TopicState {
                tx,
                history: VecDeque::new(),
            }
        });
        if entry.history.len() >= MAX_HISTORY_PER_TOPIC {
            entry.history.pop_front();
        }
        entry.history.push_back(event.clone());
        entry.tx.send(event).unwrap_or(0)
    }

    pub(crate) fn recent(&self, topic: &str) -> Vec<EventNotification> {
        self.topics
            .lock_unpoisoned()
            .get(topic)
            .map(|state| state.history.iter().cloned().collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webhook_validation_blocks_ssrf_and_signs_payloads() {
        assert!(validate_webhook_url("https://hooks.example.com/ssmcp").is_ok());
        assert!(validate_webhook_url("http://hooks.example.com/ssmcp").is_err());
        assert!(validate_webhook_url("https://127.0.0.1/hook").is_err());
        assert!(validate_webhook_url("https://10.0.0.5/hook").is_err());
        assert!(validate_webhook_url("https://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_webhook_url("https://localhost:8443/hook").is_err());

        let sig = sign_webhook_payload("whsec_test", br#"{"status":"done"}"#);
        assert!(verify_webhook_signature(
            "whsec_test",
            br#"{"status":"done"}"#,
            &sig
        ));
        assert!(!verify_webhook_signature(
            "wrong",
            br#"{"status":"done"}"#,
            &sig
        ));
    }

    #[tokio::test]
    async fn event_hub_pushes_notifications_and_keeps_bounded_history() {
        let hub = EventHub::default();
        let mut rx = hub.subscribe("build/light");
        let event = EventNotification {
            event_id: "evt-1".into(),
            topic: "build/light".into(),
            status: "completed".into(),
            device: Some("light".into()),
            summary: "cargo build finished".into(),
            timestamp_ms: 1_700_000_000_000,
        };
        assert_eq!(hub.publish(event.clone()), 1);
        assert_eq!(rx.recv().await.unwrap(), event);
        assert_eq!(hub.recent("build/light"), vec![event]);
    }
}
