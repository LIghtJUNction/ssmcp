#![allow(dead_code)]
//! Ordered route fallback, background preflight hot-switching, and direct-peer
//! identity fingerprint verification.
//!
//! Keeps the Relay as a discovery broker and guaranteed fallback while letting
//! LAN / Tailscale direct paths carry data-plane traffic whenever reachable and
//! cryptographically verified against IP collisions.

use serde::{Deserialize, Serialize};
use std::time::Duration;

pub(crate) const IDENTITY_DESCRIPTOR_PATH: &str = "/.well-known/ssmcp-identity";
pub(crate) const IDENTITY_PROTOCOL: &str = "ssmcp-identity-v1";

/// Public device/relay identity descriptor served on `/.well-known/ssmcp-identity`
/// so clients verify peer identity before sending credentials over a LAN/Tailscale IP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct IdentityDescriptor {
    pub(crate) protocol: String,
    pub(crate) fingerprint: String,
    pub(crate) origin: String,
    #[serde(default)]
    pub(crate) capabilities: Vec<String>,
}

/// Transport class ordered from lowest-latency direct path to fallback relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RouteKind {
    LanDirect = 0,
    TailscaleDirect = 1,
    VpsRelay = 2,
    WorkerRelay = 3,
}

impl RouteKind {
    pub(crate) const fn is_direct(self) -> bool {
        matches!(self, Self::LanDirect | Self::TailscaleDirect)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RouteCandidate {
    pub(crate) id: String,
    pub(crate) url: String,
    pub(crate) kind: RouteKind,
    /// Expected peer SHA-256 fingerprint (hex or base64url). Required on direct
    /// routes to prevent sending credentials to a different host after IP reuse.
    #[serde(default)]
    pub(crate) expected_fingerprint: Option<String>,
    /// Lower numeric priority is preferred first.
    #[serde(default)]
    pub(crate) priority: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProbeOutcome {
    pub(crate) reachable: bool,
    pub(crate) rtt: Duration,
    pub(crate) observed_fingerprint: Option<String>,
    pub(crate) error: Option<String>,
}

impl ProbeOutcome {
    pub(crate) fn ok(rtt: Duration, observed_fingerprint: Option<String>) -> Self {
        Self {
            reachable: true,
            rtt,
            observed_fingerprint,
            error: None,
        }
    }

    pub(crate) fn failed(reason: impl Into<String>) -> Self {
        Self {
            reachable: false,
            rtt: Duration::ZERO,
            observed_fingerprint: None,
            error: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RouteSwitch {
    Kept,
    Upgraded {
        from: String,
        to: String,
        rtt: Duration,
    },
    Fallback {
        from: String,
        to: String,
        reason: String,
    },
    NoRoute,
}

/// Constant-time, case-insensitive comparison of normalized SHA-256 fingerprints.
pub(crate) fn verify_peer_identity(
    candidate: &RouteCandidate,
    observed: Option<&str>,
) -> std::result::Result<(), &'static str> {
    let Some(expected) = candidate.expected_fingerprint.as_deref() else {
        // Direct routes without a pinned fingerprint fail closed when an
        // observed descriptor is absent; callers should pin fingerprints for LAN.
        if candidate.kind.is_direct() && observed.is_none() {
            return Err("direct route missing peer identity descriptor");
        }
        return Ok(());
    };
    let Some(observed) = observed else {
        return Err("peer did not present an identity fingerprint");
    };
    let expected = normalize_fingerprint(expected);
    let observed = normalize_fingerprint(observed);
    if expected.is_empty() || expected.len() != observed.len() {
        return Err("peer identity fingerprint mismatch");
    }
    let mut diff = 0u8;
    for (a, b) in expected.as_bytes().iter().zip(observed.as_bytes()) {
        diff |= a ^ b;
    }
    if diff == 0 {
        Ok(())
    } else {
        Err("peer identity fingerprint mismatch")
    }
}

fn normalize_fingerprint(raw: &str) -> String {
    raw.trim()
        .strip_prefix("sha256:")
        .unwrap_or(raw.trim())
        .chars()
        .filter(|ch| *ch != ':' && !ch.is_whitespace())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

/// Stateful ordered-route selector supporting initial fallback, background
/// preflight hot-upgrades, and automatic degradation back to relay.
pub(crate) struct RouteSelector {
    candidates: Vec<RouteCandidate>,
    active_index: Option<usize>,
    last_rtt: Option<Duration>,
}

impl RouteSelector {
    pub(crate) fn new(mut candidates: Vec<RouteCandidate>) -> Self {
        candidates.sort_by(|a, b| {
            (a.priority, a.kind, a.id.as_str()).cmp(&(b.priority, b.kind, b.id.as_str()))
        });
        Self {
            candidates,
            active_index: None,
            last_rtt: None,
        }
    }

    pub(crate) fn active(&self) -> Option<&RouteCandidate> {
        self.active_index.and_then(|idx| self.candidates.get(idx))
    }

    pub(crate) fn last_rtt(&self) -> Option<Duration> {
        self.last_rtt
    }

    /// Select the highest-priority reachable route that passes identity verification.
    pub(crate) fn select_initial<F>(&mut self, mut probe: F) -> Option<&RouteCandidate>
    where
        F: FnMut(&RouteCandidate) -> ProbeOutcome,
    {
        for (idx, candidate) in self.candidates.iter().enumerate() {
            let outcome = probe(candidate);
            if !outcome.reachable {
                continue;
            }
            if verify_peer_identity(candidate, outcome.observed_fingerprint.as_deref()).is_err() {
                continue;
            }
            self.active_index = Some(idx);
            self.last_rtt = Some(outcome.rtt);
            return self.candidates.get(idx);
        }
        self.active_index = None;
        self.last_rtt = None;
        None
    }

    /// Probe strictly higher-priority routes in the background. If one becomes
    /// reachable and passes identity verification, hot-switch to it.
    pub(crate) fn preflight_upgrade<F>(&mut self, mut probe: F) -> RouteSwitch
    where
        F: FnMut(&RouteCandidate) -> ProbeOutcome,
    {
        let Some(current_idx) = self.active_index else {
            return match self.select_initial(probe) {
                Some(route) => RouteSwitch::Upgraded {
                    from: "none".to_owned(),
                    to: route.id.clone(),
                    rtt: self.last_rtt.unwrap_or_default(),
                },
                None => RouteSwitch::NoRoute,
            };
        };
        for idx in 0..current_idx {
            let candidate = &self.candidates[idx];
            let outcome = probe(candidate);
            if !outcome.reachable {
                continue;
            }
            if verify_peer_identity(candidate, outcome.observed_fingerprint.as_deref()).is_err() {
                continue;
            }
            let from = self.candidates[current_idx].id.clone();
            let to = candidate.id.clone();
            self.active_index = Some(idx);
            self.last_rtt = Some(outcome.rtt);
            return RouteSwitch::Upgraded {
                from,
                to,
                rtt: outcome.rtt,
            };
        }
        RouteSwitch::Kept
    }

    /// Record a transport failure on the active route and fail over to the next
    /// reachable, identity-verified route (typically a Relay).
    pub(crate) fn failover_from_active<F>(
        &mut self,
        reason: impl Into<String>,
        mut probe: F,
    ) -> RouteSwitch
    where
        F: FnMut(&RouteCandidate) -> ProbeOutcome,
    {
        let reason = reason.into();
        let failed_idx = self.active_index;
        let from = failed_idx
            .and_then(|idx| self.candidates.get(idx))
            .map(|c| c.id.clone())
            .unwrap_or_else(|| "none".to_owned());

        for (idx, candidate) in self.candidates.iter().enumerate() {
            if Some(idx) == failed_idx {
                continue;
            }
            let outcome = probe(candidate);
            if !outcome.reachable {
                continue;
            }
            if verify_peer_identity(candidate, outcome.observed_fingerprint.as_deref()).is_err() {
                continue;
            }
            self.active_index = Some(idx);
            self.last_rtt = Some(outcome.rtt);
            return RouteSwitch::Fallback {
                from,
                to: candidate.id.clone(),
                reason,
            };
        }
        self.active_index = None;
        self.last_rtt = None;
        RouteSwitch::NoRoute
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_routes() -> Vec<RouteCandidate> {
        vec![
            RouteCandidate {
                id: "worker-relay".into(),
                url: "https://ssmcp.worker.example".into(),
                kind: RouteKind::WorkerRelay,
                expected_fingerprint: None,
                priority: 30,
            },
            RouteCandidate {
                id: "lan-direct".into(),
                url: "https://192.168.1.42:8443".into(),
                kind: RouteKind::LanDirect,
                expected_fingerprint: Some("sha256:aa:bb:cc:dd".into()),
                priority: 10,
            },
            RouteCandidate {
                id: "tailscale-direct".into(),
                url: "https://100.64.0.9:8443".into(),
                kind: RouteKind::TailscaleDirect,
                expected_fingerprint: Some("aabbccdd".into()),
                priority: 20,
            },
        ]
    }

    #[test]
    fn rejects_ip_collision_on_lan_and_falls_back_to_relay() {
        let mut selector = RouteSelector::new(sample_routes());
        let chosen = selector
            .select_initial(|route| match route.id.as_str() {
                // Stranger's machine on another Wi-Fi with the same LAN IP!
                "lan-direct" => ProbeOutcome::ok(Duration::from_millis(2), Some("deadbeef".into())),
                "tailscale-direct" => ProbeOutcome::failed("unreachable"),
                "worker-relay" => ProbeOutcome::ok(Duration::from_millis(85), None),
                _ => ProbeOutcome::failed("unknown"),
            })
            .expect("should fall back to worker relay");

        assert_eq!(chosen.id, "worker-relay");
        assert_eq!(selector.last_rtt(), Some(Duration::from_millis(85)));
    }

    #[test]
    fn preflight_upgrades_from_relay_to_verified_direct_and_falls_back_on_drop() {
        let mut selector = RouteSelector::new(sample_routes());
        // Start on Worker Relay because direct routes are initially down.
        let initial = selector
            .select_initial(|route| {
                if route.id == "worker-relay" {
                    ProbeOutcome::ok(Duration::from_millis(90), None)
                } else {
                    ProbeOutcome::failed("offline")
                }
            })
            .unwrap();
        assert_eq!(initial.id, "worker-relay");

        // Background preflight discovers LAN direct is reachable with matching fingerprint.
        let switch = selector.preflight_upgrade(|route| match route.id.as_str() {
            "lan-direct" => ProbeOutcome::ok(Duration::from_millis(3), Some("AABBCCDD".into())),
            _ => ProbeOutcome::failed("skip"),
        });
        assert_eq!(
            switch,
            RouteSwitch::Upgraded {
                from: "worker-relay".into(),
                to: "lan-direct".into(),
                rtt: Duration::from_millis(3),
            }
        );
        assert_eq!(selector.active().unwrap().id, "lan-direct");

        // LAN drops; selector degrades cleanly back to Worker Relay.
        let fallback =
            selector.failover_from_active("lan timeout", |route| match route.id.as_str() {
                "tailscale-direct" => ProbeOutcome::failed("down"),
                "worker-relay" => ProbeOutcome::ok(Duration::from_millis(80), None),
                _ => ProbeOutcome::failed("down"),
            });
        assert_eq!(
            fallback,
            RouteSwitch::Fallback {
                from: "lan-direct".into(),
                to: "worker-relay".into(),
                reason: "lan timeout".into(),
            }
        );
        assert_eq!(selector.active().unwrap().id, "worker-relay");
    }
}
