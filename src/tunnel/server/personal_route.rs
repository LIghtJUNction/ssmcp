//! Receiver half of the isolated personal-route bridge. Snapshot generations
//! are minted by the receiver for an exact active publisher, never selected
//! by a consumer. No public route or automatic registration worker is added.
use super::*;
use crate::tunnel::auth::Account;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Channels {
    ready: usize,
    generation: Option<String>,
}

/// Actual successfully upgraded WebSocket channel lifetime. Owner claims may
/// exist while upgrading; they alone are insufficient for registration.
pub(super) struct Ready<'a>(&'a Publisher);
impl<'a> Ready<'a> {
    pub(super) fn new(publisher: &'a Publisher) -> Result<Self> {
        let owner = publisher
            .owner
            .lock()
            .map_err(|_| "publisher owner unavailable")?;
        if !owner.as_ref().is_some_and(|(_, count)| *count > 0) {
            return Err("publisher owner unavailable".into());
        }
        let mut ready = publisher
            .registration_channels
            .lock()
            .map_err(|_| "publisher readiness unavailable")?;
        ready.ready = ready
            .ready
            .checked_add(1)
            .ok_or("publisher readiness overflow")?;
        Ok(Self(publisher))
    }
}
impl Drop for Ready<'_> {
    fn drop(&mut self) {
        if let Ok(mut ready) = self.0.registration_channels.lock() {
            ready.ready = ready.ready.saturating_sub(1);
            if ready.ready == 0 {
                ready.generation = None;
            }
        }
    }
}

fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn generation() -> Result<String> {
    let mut value = [0; 16];
    SystemRandom::new()
        .fill(&mut value)
        .map_err(|_| "publisher lease randomness unavailable")?;
    Ok(data_encoding::HEXLOWER.encode(&value))
}

struct Live {
    publisher: Weak<Publisher>,
    session: HeaderValue,
    generation: String,
}

impl Live {
    fn capture(publisher: &Arc<Publisher>, session: &HeaderValue) -> Option<Self> {
        let owner = publisher.owner.lock().ok()?;
        let (current, claimed) = owner.as_ref()?;
        if current != session || *claimed == 0 {
            return None;
        }
        let mut ready = publisher.registration_channels.lock().ok()?;
        if ready.ready == 0 || ready.ready > *claimed {
            return None;
        }
        let id = match &ready.generation {
            Some(id) => id.clone(),
            None => {
                let id = generation().ok()?;
                ready.generation = Some(id.clone());
                id
            }
        };
        Some(Self {
            publisher: Arc::downgrade(publisher),
            session: session.clone(),
            generation: id,
        })
    }

    fn channels(&self, publisher: &Arc<Publisher>) -> Option<usize> {
        if !self.publisher.ptr_eq(&Arc::downgrade(publisher)) {
            return None;
        }
        let owner = publisher.owner.lock().ok()?;
        let (current, claimed) = owner.as_ref()?;
        if current != &self.session || *claimed == 0 {
            return None;
        }
        let ready = publisher.registration_channels.lock().ok()?;
        if ready.ready == 0
            || ready.ready > *claimed
            || ready.generation.as_deref() != Some(&self.generation)
        {
            return None;
        }
        Some(ready.ready)
    }
}

pub(super) struct RouteLease {
    owner_key: String,
    device: String,
    publication: String,
    bearer: HeaderValue,
    live: Live,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    schema: u32,
    expected_revision: u64,
    route_id: Option<String>,
    mount_key: String,
    device: String,
    target: String,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Operation {
    Issue {
        target: String,
    },
    Submit {
        nonce: String,
        manifest: Manifest,
        public_key: Vec<u8>,
        proof: Vec<u8>,
    },
    Commit {
        nonce: String,
    },
    Recover {
        nonce: String,
    },
}
impl Operation {
    fn valid(&self, device: &str, declared: &BTreeMap<String, String>) -> bool {
        match self {
            Self::Issue { target } => valid_target(target) && declared.contains_key(target),
            Self::Submit {
                nonce,
                manifest,
                public_key,
                proof,
            } => {
                hex(nonce, 32)
                    && manifest.schema == 1
                    && manifest.device == device
                    && valid_target(&manifest.target)
                    && hex(&manifest.mount_key, 32)
                    && manifest.route_id.as_deref().is_none_or(|id| hex(id, 32))
                    && declared.get(&manifest.target).map(String::as_str)
                        == Some(manifest.mount_key.as_str())
                    && public_key.len() == 32
                    && proof.len() == 64
            }
            Self::Commit { nonce } | Self::Recover { nonce } => hex(nonce, 32),
        }
    }
}
fn valid_target(target: &str) -> bool {
    target != "/"
        && !target.starts_with("/_")
        && target.len() <= 4096
        && crate::config::valid_mount(target)
        && !crate::config::reserved_mount(target)
        && !crate::proxy::is_guide_path(target)
}

impl Relay {
    /// Called only for the explicitly negotiated publisher after actual
    /// upgrade. Re-authenticate exact Publish audience, owner and session
    /// before obtaining the receiver generation. No consumer can pass a
    /// caller-selected subject or arbitrary owner.
    pub(super) fn personal_route_lease(
        &self,
        username: &str,
        device: &str,
        session: &HeaderValue,
        bearer: &HeaderValue,
    ) -> Option<RouteLease> {
        if !self.meter.as_ref()?.personal_route_registry_v1()
            || !crate::config::valid_name(username)
            || username.len() > 64
            || !valid_publisher(device)
        {
            return None;
        }
        let publication = self.resource(&format!("/tunnel/{username}"));
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, bearer.clone());
        let identity @ Account::OAuth(_) =
            self.credentials
                .bearer(&headers, Scope::Publish, &publication)?
        else {
            return None;
        };
        let owner_key = identity.key();
        let publisher = self
            .accounts
            .lock()
            .ok()?
            .get(&owner_key)?
            .get(device)?
            .upgrade()?;
        let live = Live::capture(&publisher, session)?;
        let mut bearer = bearer.clone();
        bearer.set_sensitive(true);
        Some(RouteLease {
            owner_key,
            device: device.into(),
            publication,
            bearer,
            live,
        })
    }
}

impl RouteLease {
    fn current(&self, relay: &Relay) -> Option<(usize, BTreeSet<String>)> {
        let accounts = relay.accounts.lock().ok()?;
        let owner = accounts.get(&self.owner_key)?;
        let publisher = owner.get(&self.device)?.upgrade()?;
        let channels = self.live.channels(&publisher)?;
        // The receiver derives its own current owner catalog. Never trust a
        // publisher-provided list of other devices, and never disclose names
        // from another account.
        let legacy = owner
            .iter()
            .filter(|(name, peer)| {
                *name != &self.device && peer.upgrade().is_some_and(|p| p.connected())
            })
            .map(|(name, _)| name.clone())
            .collect::<BTreeSet<_>>();
        Some((channels, legacy))
    }

    /// The manifest must be obtained from the negotiated publisher capability,
    /// not a public request. No implicit source selection, retry, or alias ACL
    /// is implemented by this narrow bridge.
    pub(super) async fn call(
        &self,
        relay: &Relay,
        declared: &BTreeMap<String, String>,
        operation: Operation,
    ) -> std::result::Result<serde_json::Value, StatusCode> {
        if !operation.valid(&self.device, declared)
            || declared.len() > 128
            || declared
                .iter()
                .any(|(target, key)| !valid_target(target) || !hex(key, 32))
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let (channels, legacy) = self.current(relay).ok_or(StatusCode::FORBIDDEN)?;
        if legacy.len() > 4096
            || legacy
                .iter()
                .any(|device| device != "default" && !valid_publisher(device))
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let envelope = serde_json::json!({
            "publish_resource":self.publication,
            "lease":{"connection":self.live.generation,"channels":channels,"device":self.device,
                     "declared_targets":declared,"legacy_devices":legacy},
            "request":operation
        });
        let result = relay
            .meter
            .as_ref()
            .ok_or(StatusCode::NOT_FOUND)?
            .personal_route(&self.bearer, &envelope)
            .await?;
        // If the channel disappeared during the request, do not return a
        // purported current lease receipt. Any durable identity commit stays
        // offline; no permission or alias exists to revive.
        self.current(relay).ok_or(StatusCode::FORBIDDEN)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Optional, isolated paired fixture for the actual receiver→Meter HTTP
    /// bridge. Real auth parsing, scoped Meter connection and live-generation
    /// handling; synthetic channel readiness (no public listener).
    #[cfg(unix)]
    #[tokio::test]
    async fn paired_meter_receiver_fixture() {
        use std::path::PathBuf;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let Some(root) = std::env::var_os("SSMCP_PERSONAL_ROUTE_RECEIVER_FIXTURE") else {
            return;
        };
        let root = PathBuf::from(root);
        let key = std::env::var("MOUNT_TEST_RECEIVER").unwrap();
        let bearer = HeaderValue::from_str(&format!(
            "Bearer {}",
            std::env::var("SSMCP_PERSONAL_ROUTE_TEST_BEARER").unwrap()
        ))
        .unwrap();
        let address = std::env::var("SSMCP_PERSONAL_ROUTE_TEST_METER").unwrap();
        let cfg: MeterConfig = toml::from_str(&format!(
            "listen={:?}\nkey_env=\"MOUNT_TEST_INTERNAL\"\npersonal_route_registry_v1=true\n",
            address
        ))
        .unwrap();
        let relay = Arc::new(Relay {
            credentials: Credentials::OAuth(ring::hmac::Key::new(
                ring::hmac::HMAC_SHA256,
                key.as_bytes(),
            )),
            meter: Some(Meter::new(cfg).unwrap()),
            native_owner_terminal: false,
            public_url: "https://route-fixture.invalid".into(),
            accounts: Mutex::new(BTreeMap::new()),
            publishers_changed: Notify::new(),
            root_sessions: Mutex::new(HashMap::new()),
            root_scopes: hosts::RootScopes::default(),
            empty_meta: Proxy::empty_meta(),
            access_sessions: access::AccessSessions::default(),
            mailboxes: Default::default(),
            transfers: crate::tunnel::server::transfer::Transfers::default(),
            networks: crate::tunnel::server::network::Networks::default(),
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, bearer.clone());
        let publication = relay.resource("/tunnel/fixture-owner");
        let identity = relay
            .credentials
            .bearer(&headers, Scope::Publish, &publication)
            .unwrap();
        let owner = identity.key();
        let listener = tokio::net::UnixListener::bind(root.join("receiver.sock")).unwrap();
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
        enum Command {
            Call {
                declared: BTreeMap<String, String>,
                operation: Operation,
            },
            Reconnect {
                device: String,
            },
            Stop,
        }
        let mut device = "fixture".to_owned();
        let mut commands = 0;
        'sessions: loop {
            let peer = Arc::new(Publisher::default());
            let session = HeaderValue::from_str(&generation().unwrap()).unwrap();
            relay.accounts.lock().unwrap().insert(
                owner.clone(),
                BTreeMap::from([(device.clone(), Arc::downgrade(&peer))]),
            );
            let _claim = peer.claim(session.clone()).unwrap();
            let ready = Ready::new(&peer).unwrap();
            let lease = relay
                .personal_route_lease("fixture-owner", &device, &session, &bearer)
                .unwrap();
            loop {
                commands += 1;
                assert!(commands <= 32, "fixture command limit");
                let (mut stream, _) = timeout(Duration::from_secs(10), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
                let len = timeout(Duration::from_secs(3), stream.read_u32())
                    .await
                    .unwrap()
                    .unwrap() as usize;
                assert!(len <= 64 * 1024);
                let mut bytes = vec![0; len];
                timeout(Duration::from_secs(3), stream.read_exact(&mut bytes))
                    .await
                    .unwrap()
                    .unwrap();
                let command: Command = serde_json::from_slice(&bytes).unwrap();
                let (reply, reconnect, stop) = match command {
                    Command::Call {
                        declared,
                        operation,
                    } => {
                        let result = lease.call(&relay, &declared, operation).await;
                        (
                            match result {
                                Ok(value) => serde_json::json!({"status":200,"data":value}),
                                Err(status) => serde_json::json!({"status":status.as_u16()}),
                            },
                            None,
                            false,
                        )
                    }
                    Command::Reconnect { device } => {
                        assert!(valid_publisher(&device));
                        (serde_json::json!({"status":200}), Some(device), false)
                    }
                    Command::Stop => (serde_json::json!({"status":200}), None, true),
                };
                let bytes = serde_json::to_vec(&reply).unwrap();
                stream.write_u32(bytes.len() as u32).await.unwrap();
                stream.write_all(&bytes).await.unwrap();
                if stop {
                    break 'sessions;
                }
                if let Some(next) = reconnect {
                    drop(ready);
                    assert!(lease.current(&relay).is_none());
                    device = next;
                    continue 'sessions;
                }
            }
        }
    }

    #[test]
    fn exact_ready_generation_rejects_pending_upgrade_foreign_and_reconnect() {
        let peer = Arc::new(Publisher::default());
        let foreign = Arc::new(Publisher::default());
        let session = HeaderValue::from_static("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        let other = HeaderValue::from_static("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
        assert!(Live::capture(&peer, &session).is_none());
        let claim = peer.claim(session.clone()).unwrap();
        assert!(Live::capture(&peer, &session).is_none()); // pending upgrade
        let channel = Ready::new(&peer).unwrap();
        assert!(Live::capture(&peer, &other).is_none());
        let live = Live::capture(&peer, &session).unwrap();
        assert_eq!(live.channels(&peer), Some(1));
        assert!(live.channels(&foreign).is_none());
        let second_claim = peer.claim(session.clone()).unwrap();
        let second = Ready::new(&peer).unwrap();
        assert_eq!(live.channels(&peer), Some(2));
        drop(channel);
        drop(claim);
        assert_eq!(live.channels(&peer), Some(1));
        drop(second);
        assert!(live.channels(&peer).is_none());
        // The same process/session can still hold a pending claim; a newly
        // upgraded channel gets an entirely fresh receiver generation.
        let fresh = Ready::new(&peer).unwrap();
        let next = Live::capture(&peer, &session).unwrap();
        assert_ne!(live.generation, next.generation);
        assert!(live.channels(&peer).is_none());
        assert_eq!(next.channels(&peer), Some(1));
        drop(fresh);
        drop(second_claim);
        assert!(next.channels(&peer).is_none());
    }
}
