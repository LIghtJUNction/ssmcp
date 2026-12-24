//! Local publisher half of the opt-in personal-route identity protocol.
//! No network endpoint or automatic invocation. A future negotiated caller
//! must supply authenticated owner/origin, a current explicit mount selection,
//! and the receiver's exact TLS-protected challenge. Never use this key as a
//! generic signing oracle or expose private source identity outside this module.
use super::{open_private, prepare_private_directory};
use crate::{
    Result,
    config::{Mount, Mounts},
};
use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use ring::{
    digest, hmac,
    rand::{SecureRandom, SystemRandom},
    signature::{Ed25519KeyPair, KeyPair},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use url::Url;

const LIMIT: u64 = 128 * 1024;
const ROUTES: usize = 128;
const DOMAIN: &str = "ssmcp-owner-route-registration-v1";

fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn nonce() -> Result<String> {
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "route identity randomness unavailable")?;
    Ok(HEXLOWER.encode(&bytes))
}
fn private_single(file: &File) -> Result<()> {
    if file.metadata()?.nlink() != 1 {
        return Err("route identity file must have exactly one link".into());
    }
    Ok(())
}
fn owner_valid(owner: &str) -> bool {
    owner
        .parse::<u64>()
        .is_ok_and(|n| n > 0 && n.to_string() == owner)
        || owner
            .strip_prefix("oidc-")
            .is_some_and(|hash| hex(hash, 64))
}
fn origin_valid(input: &str) -> bool {
    Url::parse(input).is_ok_and(|url| {
        url.scheme() == "https"
            && url.origin().ascii_serialization() == input
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}
fn target_valid(target: &str) -> bool {
    target != "/"
        && !target.starts_with("/_")
        && target.len() <= 4096
        && crate::config::valid_mount(target)
        && !crate::config::reserved_mount(target)
        && !crate::proxy::is_guide_path(target)
}
fn device_valid(device: &str) -> bool {
    device != "default" && device.len() <= 64 && crate::config::valid_publisher(device)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    schema: u32,
    secret: String,
    mounts: BTreeMap<String, LocalMount>,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalMount {
    /// HMAC with installation secret; raw native metadata is never persisted.
    source: String,
    mount_key: String,
    route_id: Option<String>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Challenge {
    nonce: String,
    origin: String,
    owner: String,
    expires: u64,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Offer {
    challenge: Challenge,
    expected_revision: u64,
    device: String,
    target: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    expected_revision: u64,
    route_id: Option<String>,
    mount_key: String,
    device: String,
    target: String,
}
/// Wire public proof contains no native path, inode, source digest or secret.
#[derive(Serialize)]
pub(super) struct Proof {
    nonce: String,
    manifest: Manifest,
    public_key: Vec<u8>,
    proof: Vec<u8>,
}

pub(super) struct Identity {
    _lease: File,
    directory: PathBuf,
    origin: String,
    owner: String,
    stored: Stored,
    signing: Ed25519KeyPair,
    selected: BTreeSet<String>,
    /// Any failed durable update invalidates this process's identity.
    failed: bool,
}

impl Identity {
    // Call only after the publisher's authenticated scope has been verified.
    // One opt-in active local installation per exact owner/origin; legacy
    // channels and other relay accounts do not use this state or lease.
    pub(super) fn open(root: &Path, origin: &str, owner: &str, initialize: bool) -> Result<Self> {
        if !origin_valid(origin) || !owner_valid(owner) {
            return Err("invalid authenticated route identity scope".into());
        }
        prepare_private_directory(root)?;
        let scope = HEXLOWER.encode(
            digest::digest(
                &digest::SHA256,
                &serde_json::to_vec(&("ssmcp-local-route-identity-v1", origin, owner))?,
            )
            .as_ref(),
        );
        let directory = root.join(scope);
        prepare_private_directory(&directory)?;
        let lease = open_private(&directory.join("lease"), true)?;
        private_single(&lease)?;
        lease
            .try_lock()
            .map_err(|_| "route identity already active")?;
        let path = directory.join("identity.json");
        let (stored, initialize) = match open_private(&path, false) {
            Ok(file) => {
                private_single(&file)?;
                let mut data = Vec::new();
                file.take(LIMIT + 1).read_to_end(&mut data)?;
                if data.len() as u64 > LIMIT {
                    return Err("route identity exceeds limit".into());
                }
                let state: Stored =
                    serde_json::from_slice(&data).map_err(|_| "invalid local route identity")?;
                (state, false)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && initialize => {
                let secret = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                    .map_err(|_| "route signing key generation failed")?;
                (
                    Stored {
                        schema: 1,
                        secret: BASE64URL_NOPAD.encode(secret.as_ref()),
                        mounts: BTreeMap::new(),
                    },
                    true,
                )
            }
            Err(e) => return Err(e.into()),
        };
        if stored.schema != 1
            || stored.secret.len() > 512
            || stored.mounts.len() > ROUTES
            || stored.mounts.iter().any(|(target, entry)| {
                !target_valid(target)
                    || !hex(&entry.source, 64)
                    || !hex(&entry.mount_key, 32)
                    || entry.route_id.as_deref().is_some_and(|id| !hex(id, 32))
            })
        {
            return Err("invalid local route identity".into());
        }
        let key = BASE64URL_NOPAD
            .decode(stored.secret.as_bytes())
            .map_err(|_| "invalid route key")?;
        let signing = Ed25519KeyPair::from_pkcs8(&key).map_err(|_| "invalid route key")?;
        let mut identity = Self {
            _lease: lease,
            directory,
            origin: origin.into(),
            owner: owner.into(),
            stored,
            signing,
            selected: BTreeSet::new(),
            failed: false,
        };
        if initialize {
            identity.persist()?;
        }
        Ok(identity)
    }

    fn persist(&mut self) -> Result<()> {
        if self.failed {
            return Err("route identity unavailable".into());
        }
        let result = (|| -> Result<()> {
            let bytes = serde_json::to_vec(&self.stored)?;
            if bytes.len() as u64 > LIMIT {
                return Err("route identity exceeds limit".into());
            }
            // Single fixed staging file: recover only under the exact private writer lease.
            let staging = self.directory.join("identity.pending");
            match open_private(&staging, false) {
                Ok(file) => {
                    private_single(&file)?;
                    drop(file);
                    fs::remove_file(&staging)?;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&staging)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(staging, self.directory.join("identity.json"))?;
            File::open(&self.directory)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    /// Only an explicitly selected existing exact native directory mount.
    /// No path probing or implicit primary selection occurs here.
    fn local_source(&self, mounts: &Mounts, target: &str) -> Result<String> {
        if !target_valid(target) {
            return Err("invalid explicit personal route target".into());
        }
        let mount = mounts
            .get(target)
            .ok_or("explicit personal route mount unavailable")?;
        let Mount::Native(native) = mount.unrestricted() else {
            return Err("personal route requires a declared native directory".into());
        };
        let local = native.personal_directory_identity()?;
        let bytes = serde_json::to_vec(&(
            "ssmcp-local-directory-source-v1",
            target,
            mount.mode(),
            local,
        ))?;
        let key = hmac::Key::new(hmac::HMAC_SHA256, self.stored.secret.as_bytes());
        Ok(HEXLOWER.encode(hmac::sign(&key, &bytes).as_ref()))
    }

    /// Reconcile the complete explicit selection on startup and every applied
    /// config reload. Removing a selection forgets its local route key; adding
    /// it later always needs a fresh owner-approved registration. A failed
    /// selection validation leaves the current signer unavailable.
    pub(super) fn select(&mut self, mounts: &Mounts, selected: BTreeSet<String>) -> Result<()> {
        self.selected.clear();
        if self.failed || selected.len() > ROUTES {
            return Err("local personal route selection unavailable".into());
        }
        // Reconcile every selected source in the same durable transaction.
        // Deferring rotation until an eventual proof would let a successful
        // source swap->restore (or mode flip->restore) resurrect the old key.
        let mut next = BTreeMap::new();
        for target in &selected {
            let source = self.local_source(mounts, target)?;
            let entry = match self
                .stored
                .mounts
                .get(target)
                .filter(|old| old.source == source)
            {
                Some(old) => old.clone(),
                None => LocalMount {
                    source,
                    mount_key: nonce()?,
                    route_id: None,
                },
            };
            next.insert(target.clone(), entry);
        }
        if self.stored.mounts != next {
            self.stored.mounts = next;
            self.persist()?;
        }
        self.selected = selected;
        Ok(())
    }

    /// Recheck the opened source each time. A source swap changes the opaque
    /// mount key and drops the old route ID; it can never silently rebind.
    fn refresh(&mut self, mounts: &Mounts, target: &str) -> Result<LocalMount> {
        if self.failed || !self.selected.contains(target) {
            return Err("route identity selection unavailable".into());
        }
        let source = self.local_source(mounts, target)?;
        if let Some(old) = self
            .stored
            .mounts
            .get(target)
            .filter(|old| old.source == source)
        {
            return Ok(old.clone());
        }
        if self.stored.mounts.len() >= ROUTES && !self.stored.mounts.contains_key(target) {
            return Err("local personal route capacity reached".into());
        }
        let entry = LocalMount {
            source,
            mount_key: nonce()?,
            route_id: None,
        };
        self.stored.mounts.insert(target.into(), entry.clone());
        self.persist()?;
        Ok(entry)
    }

    pub(super) fn manifest_key(&mut self, mounts: &Mounts, target: &str) -> Result<String> {
        Ok(self.refresh(mounts, target)?.mount_key)
    }

    /// Sign only the precise protocol offer for the currently selected mount.
    /// Caller must be on the negotiated authenticated current publisher lease.
    pub(super) fn proof(
        &mut self,
        mounts: &Mounts,
        device: &str,
        selected: &str,
        offer_bytes: &[u8],
        now: u64,
    ) -> Result<Proof> {
        if offer_bytes.len() > 16 * 1024 || !device_valid(device) {
            return Err("invalid route challenge".into());
        }
        let offer: Offer =
            serde_json::from_slice(offer_bytes).map_err(|_| "invalid route challenge")?;
        if offer.challenge.origin != self.origin
            || offer.challenge.owner != self.owner
            || !hex(&offer.challenge.nonce, 32)
            || offer.challenge.expires <= now
            || offer.challenge.expires.saturating_sub(now) > 120
            || offer.device != device
            || offer.target != selected
        {
            return Err("route challenge differs from authenticated selection".into());
        }
        let local = self.refresh(mounts, selected)?;
        let manifest = Manifest {
            schema: 1,
            expected_revision: offer.expected_revision,
            route_id: local.route_id,
            mount_key: local.mount_key,
            device: device.into(),
            target: selected.into(),
        };
        let bytes = serde_json::to_vec(&(DOMAIN, &offer.challenge, &manifest))?;
        let signature = self.signing.sign(&bytes);
        Ok(Proof {
            nonce: offer.challenge.nonce,
            manifest,
            public_key: self.signing.public_key().as_ref().to_vec(),
            proof: signature.as_ref().to_vec(),
        })
    }

    /// Called only after receiver returns the owner-approved committed route
    /// ID for this exact manifest. It cannot recreate a retired registration.
    pub(super) fn remember_route(
        &mut self,
        mounts: &Mounts,
        target: &str,
        expected_key: &str,
        route_id: &str,
    ) -> Result<()> {
        if !hex(route_id, 32) {
            return Err("invalid committed route identity".into());
        }
        let mut entry = self.refresh(mounts, target)?;
        if entry.mount_key != expected_key
            || entry.route_id.as_deref().is_some_and(|id| id != route_id)
        {
            return Err("personal route source or binding changed".into());
        }
        if entry.route_id.as_deref() == Some(route_id) {
            return Ok(());
        }
        entry.route_id = Some(route_id.into());
        self.stored.mounts.insert(target.into(), entry);
        self.persist()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::native::NativeMount;
    use std::{
        os::unix::fs::{DirBuilderExt, PermissionsExt},
        sync::Arc,
    };
    fn dir_mount(path: &Path) -> Mount {
        Mount::Native(Arc::new(NativeMount::open_auto(path).unwrap()))
    }
    fn offer(origin: &str, owner: &str, target: &str, device: &str) -> Vec<u8> {
        serde_json::to_vec(&Offer {
            challenge: Challenge {
                nonce: nonce().unwrap(),
                origin: origin.into(),
                owner: owner.into(),
                expires: 100,
            },
            expected_revision: 3,
            device: device.into(),
            target: target.into(),
        })
        .unwrap()
    }
    /// Optional inter-repository test helper. It is invoked only by the
    /// synthetic Meter fixture, never by an installed SSMCP binary. The
    /// origin/owner/target are fixed test identities, not a signing service.
    #[test]
    fn paired_meter_fixture() {
        let Some(root) = std::env::var_os("SSMCP_PERSONAL_ROUTE_FIXTURE") else {
            return;
        };
        let root = PathBuf::from(root);
        prepare_private_directory(&root).unwrap();
        let phase = std::env::var("SSMCP_PERSONAL_ROUTE_PHASE").unwrap();
        let device =
            std::env::var("SSMCP_PERSONAL_ROUTE_DEVICE").unwrap_or_else(|_| "fixture".into());
        let mounts = Mounts::from([("/docs".into(), dir_mount(&root.join("source")))]);
        let initialize = std::env::var_os("SSMCP_PERSONAL_ROUTE_INIT").is_some();
        let mut identity = Identity::open(
            &root.join("identity"),
            "https://route-fixture.invalid",
            "123",
            initialize,
        )
        .unwrap();
        identity
            .select(&mounts, BTreeSet::from(["/docs".into()]))
            .unwrap();
        let output = match phase.as_str() {
            "key" => {
                serde_json::json!({"mount_key":identity.manifest_key(&mounts,"/docs").unwrap()})
            }
            "proof" => {
                let offer = fs::read(root.join("offer.json")).unwrap();
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs();
                serde_json::to_value(
                    identity
                        .proof(&mounts, &device, "/docs", &offer, now)
                        .unwrap(),
                )
                .unwrap()
            }
            "remember" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct FixtureCommit {
                    route_id: String,
                    mount_key: String,
                    installation: String,
                }
                let result: FixtureCommit =
                    serde_json::from_slice(&fs::read(root.join("commit.json")).unwrap()).unwrap();
                assert_eq!(
                    result.installation,
                    HEXLOWER.encode(
                        digest::digest(&digest::SHA256, identity.signing.public_key().as_ref())
                            .as_ref()
                    )
                );
                identity
                    .remember_route(&mounts, "/docs", &result.mount_key, &result.route_id)
                    .unwrap();
                serde_json::json!({"remembered":true})
            }
            _ => panic!("unexpected isolated fixture phase"),
        };
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.join("result.json"))
            .unwrap();
        out.write_all(&serde_json::to_vec(&output).unwrap())
            .unwrap();
    }

    #[test]
    fn persistent_directory_keys_scope_source_and_proof() {
        let temp = std::env::temp_dir().join(format!("ssmcp-route-{}", nonce().unwrap()));
        fs::DirBuilder::new().mode(0o700).create(&temp).unwrap();
        let state = temp.join("identity");
        let first = temp.join("first");
        let second = temp.join("second");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        let mut mounts = Mounts::from([("/docs".into(), dir_mount(&first))]);
        // The platform must provide persistent creation identity; unsupported
        // filesystems fail closed without weakening legacy publisher behavior.
        if let Mount::Native(native) = &mounts["/docs"] {
            if native.personal_directory_identity().is_err() {
                eprintln!(
                    "filesystem lacks durable birth identity; candidate must remain unavailable"
                );
                fs::remove_dir_all(&temp).unwrap();
                return;
            }
        }
        assert!(Identity::open(&state, "https://relay.invalid", "42", false).is_err());
        let mut identity = Identity::open(&state, "https://relay.invalid", "42", true).unwrap();
        assert!(Identity::open(&state, "https://relay.invalid", "42", false).is_err());
        identity
            .select(&mounts, BTreeSet::from(["/docs".into()]))
            .unwrap();
        let id = identity.manifest_key(&mounts, "/docs").unwrap();
        let packet = identity
            .proof(
                &mounts,
                "phone",
                "/docs",
                &offer("https://relay.invalid", "42", "/docs", "phone"),
                1,
            )
            .unwrap();
        assert_eq!(packet.manifest.mount_key, id);
        let key = packet.public_key.clone();
        let route = nonce().unwrap();
        identity
            .remember_route(&mounts, "/docs", &id, &route)
            .unwrap();
        assert!(
            identity
                .proof(
                    &mounts,
                    "phone",
                    "/docs",
                    &offer("https://other.invalid", "42", "/docs", "phone"),
                    1
                )
                .is_err()
        );
        assert!(
            identity
                .proof(
                    &mounts,
                    "phone",
                    "/docs",
                    &offer("https://relay.invalid", "43", "/docs", "phone"),
                    1
                )
                .is_err()
        );
        assert!(
            identity
                .proof(
                    &mounts,
                    "phone",
                    "/docs",
                    &offer("https://relay.invalid", "42", "/different", "phone"),
                    1
                )
                .is_err()
        );
        assert!(
            identity
                .proof(
                    &mounts,
                    "phone",
                    "/docs",
                    &offer("https://relay.invalid", "42", "/docs", "phone"),
                    100
                )
                .is_err()
        );
        let path = identity.directory.join("identity.json");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        drop(identity);
        fs::write(first.join("ordinary-content"), b"hello").unwrap();
        let mut identity = Identity::open(&state, "https://relay.invalid", "42", false).unwrap();
        mounts.insert("/docs".into(), dir_mount(&first));
        identity
            .select(&mounts, BTreeSet::from(["/docs".into()]))
            .unwrap();
        let bytes = offer("https://relay.invalid", "42", "/docs", "renamed");
        let packet = identity
            .proof(&mounts, "renamed", "/docs", &bytes, 1)
            .unwrap();
        assert_eq!(packet.manifest.mount_key, id);
        assert_eq!(packet.manifest.route_id.as_deref(), Some(route.as_str()));
        assert_eq!(packet.public_key, key);
        let received: Offer = serde_json::from_slice(&bytes).unwrap();
        let signed = serde_json::to_vec(&(DOMAIN, received.challenge, &packet.manifest)).unwrap();
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &packet.public_key)
            .verify(&signed, &packet.proof)
            .unwrap();
        let serialized = serde_json::to_string(&packet).unwrap();
        assert!(!serialized.contains(&identity.stored.secret));
        assert!(!serialized.contains(&first.to_string_lossy().to_string()));
        assert!(!serialized.contains(&identity.stored.mounts["/docs"].source));
        // Unchanged reload is durable-idempotent. A successful source swap
        // and restore without *any* intervening manifest/proof must rotate
        // both times, even when restoration looks like the original source.
        let stable = fs::read(&path).unwrap();
        let selection = BTreeSet::from(["/docs".into()]);
        identity.select(&mounts, selection.clone()).unwrap();
        assert_eq!(fs::read(&path).unwrap(), stable);
        mounts.insert("/docs".into(), dir_mount(&second));
        identity.select(&mounts, selection.clone()).unwrap();
        let swapped = identity.stored.mounts["/docs"].mount_key.clone();
        assert_ne!(swapped, id);
        assert!(identity.stored.mounts["/docs"].route_id.is_none());
        mounts.insert("/docs".into(), dir_mount(&first));
        identity.select(&mounts, selection.clone()).unwrap();
        let restored = identity.stored.mounts["/docs"].mount_key.clone();
        assert_ne!(restored, swapped);
        assert_ne!(restored, id);
        assert!(identity.stored.mounts["/docs"].route_id.is_none());
        let restored_route = nonce().unwrap();
        identity
            .remember_route(&mounts, "/docs", &restored, &restored_route)
            .unwrap();
        mounts.insert("/docs".into(), dir_mount(&first).with_mode(0o500));
        identity.select(&mounts, selection.clone()).unwrap();
        let mode = identity.stored.mounts["/docs"].mount_key.clone();
        assert_ne!(mode, restored);
        assert!(identity.stored.mounts["/docs"].route_id.is_none());
        mounts.insert("/docs".into(), dir_mount(&first));
        identity.select(&mounts, selection).unwrap();
        let id = identity.stored.mounts["/docs"].mount_key.clone();
        assert_ne!(id, mode);
        assert_ne!(id, restored);
        assert!(identity.stored.mounts["/docs"].route_id.is_none());
        let route = nonce().unwrap();
        identity
            .remember_route(&mounts, "/docs", &id, &route)
            .unwrap();
        // Explicit source change, same mount target. Old committed ID cannot be used.
        mounts.insert("/docs".into(), dir_mount(&second));
        let new_id = identity.manifest_key(&mounts, "/docs").unwrap();
        assert_ne!(new_id, id);
        assert!(
            identity
                .remember_route(&mounts, "/docs", &id, &route)
                .is_err()
        );
        let packet = identity
            .proof(
                &mounts,
                "renamed",
                "/docs",
                &offer("https://relay.invalid", "42", "/docs", "renamed"),
                1,
            )
            .unwrap();
        assert_eq!(packet.manifest.route_id, None);
        mounts.insert("/synthetic".into(), Mount::Directory);
        assert!(
            identity
                .select(&mounts, BTreeSet::from(["/synthetic".into()]))
                .is_err()
        );
        assert!(
            identity
                .select(&mounts, BTreeSet::from(["/".into()]))
                .is_err()
        );
        mounts.insert("/file".into(), dir_mount(&first.join("ordinary-content")));
        assert!(
            identity
                .select(&mounts, BTreeSet::from(["/file".into()]))
                .is_err()
        );
        identity.select(&mounts, BTreeSet::new()).unwrap();
        assert!(identity.manifest_key(&mounts, "/docs").is_err());
        identity
            .select(&mounts, BTreeSet::from(["/docs".into()]))
            .unwrap();
        assert_ne!(identity.manifest_key(&mounts, "/docs").unwrap(), new_id);
        let other = Identity::open(&state, "https://relay.invalid", "43", true).unwrap();
        assert_ne!(other.signing.public_key().as_ref(), key.as_slice());
        assert!(!owner_valid("mutable-handle"));
        println!("actual native directory birth identity, durable key and signed proof verified");
        drop(other);
        // Missing established state is never silently regenerated by a reconnect.
        let established = identity.directory.join("identity.json");
        drop(identity);
        fs::remove_file(&established).unwrap();
        assert!(Identity::open(&state, "https://relay.invalid", "42", false).is_err());
        // Corrupt data is not replaced even with an explicit initialization flag.
        fs::write(&established, b"corrupt").unwrap();
        fs::set_permissions(&established, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(Identity::open(&state, "https://relay.invalid", "42", true).is_err());
        fs::remove_dir_all(temp).unwrap();
    }
}
