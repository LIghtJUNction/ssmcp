//! Explicit trust in the TLS public key of each remote HTTPS authority.
//!
//! Call only after the normal rustls handshake, and before any HTTP bytes.
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use data_encoding::BASE64_NOPAD;
use rustls::{pki_types::CertificateDer, server::ParsedCertificate};
use serde::{Deserialize, Serialize};
use url::{Position, Url};

use crate::Result;

const STORE_LIMIT: u64 = 64 * 1024;
const USAGE: &str = "Usage: ssmcp trust list\n       ssmcp trust add HOST:PORT SHA256:FINGERPRINT\n       ssmcp trust remove HOST:PORT SHA256:EXPECTED_FINGERPRINT";

#[derive(Clone)]
pub(crate) struct Store {
    directory: PathBuf,
    path: PathBuf,
}

struct UpdateLock(File);

impl Drop for UpdateLock {
    fn drop(&mut self) {
        // Closing only this descriptor can leave a flock held by a concurrent
        // fork until exec. Release at the end of our protected update instead.
        let _ = self.0.unlock();
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Known {
    version: u8,
    servers: BTreeMap<String, String>,
}

impl Default for Known {
    fn default() -> Self {
        Self {
            version: 1,
            servers: BTreeMap::new(),
        }
    }
}

/// A verified TLS peer that still needs an explicit local trust decision.
/// Keep this structured so native menus never parse security decisions from text.
#[derive(Clone, Debug)]
pub(crate) struct UntrustedServer {
    pub(crate) authority: String,
    pub(crate) fingerprint: String,
    pub(crate) purpose: String,
}

impl std::fmt::Display for UntrustedServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Untrusted server for {}: https://{}\nTLS public key (SPKI): {}\nConnection blocked before HTTP or credentials; this mode cannot ask for trust.\nVerify the fingerprint with the server operator, then explicitly run:\n  ssmcp trust add '{}' '{}'",
            self.purpose, self.authority, self.fingerprint, self.authority, self.fingerprint
        )
    }
}

impl std::error::Error for UntrustedServer {}

/// HTTPS and WSS share the same TLS authority; default ports remain explicit.
fn authority(url: &Url) -> Result<String> {
    if !matches!(url.scheme(), "https" | "wss")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(
            "server trust requires an HTTPS or WSS endpoint without user information".into(),
        );
    }
    let port = url
        .port_or_known_default()
        .filter(|port| *port != 0)
        .ok_or("server trust requires a valid TLS port")?;
    if url.host_str().is_none() {
        return Err("server trust requires a host".into());
    }
    Ok(format!(
        "{}:{port}",
        &url[Position::BeforeHost..Position::AfterHost]
    ))
}

fn explicit_authority(value: &str) -> Result<String> {
    let parsed: axum::http::uri::Authority = value.parse()?;
    if parsed.port_u16().is_none_or(|port| port == 0) || value.contains('@') {
        return Err("specify the exact server as HOST:PORT (use [IPv6]:PORT for IPv6)".into());
    }
    let url = Url::parse(&format!("https://{value}/"))?;
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return Err("server trust accepts HOST:PORT, not a URL or path".into());
    }
    authority(&url)
}

fn valid_fingerprint(value: &str) -> bool {
    value
        .strip_prefix("SHA256:")
        .and_then(|value| BASE64_NOPAD.decode(value.as_bytes()).ok())
        .is_some_and(|bytes| {
            bytes.len() == 32 && format!("SHA256:{}", BASE64_NOPAD.encode(&bytes)) == value
        })
}

fn fingerprint(certificates: Option<&[CertificateDer<'_>]>) -> Result<String> {
    let certificate = certificates
        .and_then(|chain| chain.first())
        .ok_or("TLS peer supplied no certificate; server identity cannot be checked")?;
    let public_key = ParsedCertificate::try_from(certificate)?.subject_public_key_info();
    let digest = ring::digest::digest(&ring::digest::SHA256, public_key.as_ref());
    Ok(format!("SHA256:{}", BASE64_NOPAD.encode(digest.as_ref())))
}

fn owned(metadata: &fs::Metadata, forbidden: u32) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid takes no arguments.
        metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & forbidden == 0
    }
    #[cfg(not(unix))]
    {
        let _ = (metadata, forbidden);
        true
    }
}

fn open_private(path: &Path, lock: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(lock).create(lock);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || !owned(&metadata, 0o077) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "server trust files must be regular files, owned by you, with mode 0600",
        ));
    }
    Ok(file)
}

impl Store {
    pub(crate) fn from_env() -> Result<Self> {
        let root = env::var_os("XDG_STATE_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                crate::config::home_dir().map(|home| {
                    home.join(if cfg!(windows) {
                        "AppData/Local"
                    } else {
                        ".local/state"
                    })
                })
            })
            .filter(|path| path.is_absolute())
            .ok_or("cannot determine the server trust directory")?;
        Self::at(root.join("ssmcp"))
    }

    /// `directory` is the same ssmcp state root that owns the OAuth directory.
    pub(crate) fn at(directory: PathBuf) -> Result<Self> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&directory)?;
        let metadata = fs::symlink_metadata(&directory)?;
        if !metadata.is_dir() || !owned(&metadata, 0o022) {
            return Err(
                "server trust directory must be owned by you and not writable by other users"
                    .into(),
            );
        }
        Ok(Self {
            path: directory.join("known_servers.json"),
            directory,
        })
    }

    fn load(&self) -> Result<Known> {
        let file = match open_private(&self.path, false) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Known::default()),
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        file.take(STORE_LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > STORE_LIMIT {
            return Err("server trust file exceeds its size limit".into());
        }
        let known: Known = serde_json::from_slice(&bytes)?;
        if known.version != 1
            || known.servers.iter().any(|(host, key)| {
                !explicit_authority(host).is_ok_and(|canonical| canonical == *host)
                    || !valid_fingerprint(key)
            })
        {
            return Err("server trust file has an unsupported version or invalid identity".into());
        }
        Ok(known)
    }

    fn changed(&self, host: &str, expected: &str, received: &str) -> crate::Error {
        format!(
            "WARNING: SERVER IDENTITY HAS CHANGED for https://{host}\nExpected TLS public key: {expected}\nReceived TLS public key: {received}\nConnection blocked before HTTP or credentials. Verify this change with the server operator.\nTrust record: {}\nAfter verification, remove only the old identity with:\n  ssmcp trust remove '{host}' '{expected}'\nThen approve the new identity separately.",
            self.path.display()
        ).into()
    }

    fn matches(&self, host: &str, key: &str) -> Result<bool> {
        match self.load()?.servers.get(host) {
            Some(expected) if expected == key => Ok(true),
            Some(expected) => Err(self.changed(host, expected, key)),
            None => Ok(false),
        }
    }

    fn lock(&self) -> Result<UpdateLock> {
        let file = open_private(&self.directory.join("known_servers.lock"), true)?;
        file.try_lock().map_err(|error| {
            format!("server trust update is already locked or unavailable: {error}")
        })?;
        Ok(UpdateLock(file))
    }

    fn save(&self, known: &Known) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(known)?;
        if bytes.len() as u64 + 1 > STORE_LIMIT {
            return Err("server trust file exceeds its size limit".into());
        }
        let mut nonce = [0u8; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
            .map_err(|_| "cannot generate a server trust temporary filename")?;
        let temp = self.directory.join(format!(
            ".known_servers-{}.tmp",
            data_encoding::HEXLOWER.encode(&nonce)
        ));
        let result = (|| -> Result<()> {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temp)?;
            file.write_all(&bytes)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            fs::rename(&temp, &self.path)?;
            #[cfg(unix)]
            File::open(&self.directory)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }

    fn add(&self, host: &str, key: &str) -> Result<()> {
        let _lock = self.lock()?;
        // A second process may have recorded an identity while the user was reading.
        let mut known = self.load()?;
        match known.servers.get(host) {
            Some(expected) if expected == key => return Ok(()),
            Some(expected) => return Err(self.changed(host, expected, key)),
            None => (),
        }
        known.servers.insert(host.to_owned(), key.to_owned());
        self.save(&known)
    }

    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    pub(crate) fn approve(&self, peer: &UntrustedServer) -> Result<()> {
        if explicit_authority(&peer.authority)? != peer.authority
            || !valid_fingerprint(&peer.fingerprint)
        {
            return Err("invalid server trust decision".into());
        }
        self.add(&peer.authority, &peer.fingerprint)
    }

    fn remove(&self, host: &str, expected: &str) -> Result<()> {
        let _lock = self.lock()?;
        let mut known = self.load()?;
        let current = known
            .servers
            .get(host)
            .ok_or("no trusted identity exists for this authority")?;
        if current != expected {
            return Err(
                "stored identity differs from the exact fingerprint supplied; nothing removed"
                    .into(),
            );
        }
        known.servers.remove(host);
        self.save(&known)
    }

    pub(crate) fn verify(
        &self,
        url: &Url,
        certificates: Option<&[CertificateDer<'_>]>,
        interactive: bool,
        purpose: &str,
    ) -> Result<()> {
        let host = authority(url)?;
        let key = fingerprint(certificates)?;
        if self.matches(&host, &key)? {
            return Ok(());
        }
        if !interactive || !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            crate::client::desktop::event(|| {
                serde_json::json!({
                    "type": "trust",
                    "authority": host,
                    "fingerprint": key,
                    "purpose": purpose,
                })
            });
            return Err(UntrustedServer {
                authority: host,
                fingerprint: key,
                purpose: purpose.to_owned(),
            }
            .into());
        }
        use crate::client::setup::tr;
        eprintln!(
            "{} {purpose}: https://{host}\n{}\nTLS {} (SPKI): {key}\n{}",
            tr("First connection for", "首次连接"),
            tr(
                "The TLS certificate and hostname passed normal verification.",
                "TLS 证书与主机名已通过基础验证。"
            ),
            tr("public key", "公钥"),
            tr(
                "Verify this fingerprint with the server operator before trusting this endpoint for SSMCP publishing.",
                "请先向中继管理员核对指纹，再信任该地址。"
            )
        );
        eprint!(
            "{}",
            tr(
                "Trust this exact server identity? Type yes to continue [no]: ",
                "是否信任此服务器身份？输入 yes 继续 [no]："
            )
        );
        io::stderr().flush()?;
        let mut answer = String::new();
        io::stdin().lock().take(129).read_line(&mut answer)?;
        if !answer.ends_with('\n') || answer.len() > 128 || answer.trim() != "yes" {
            return Err(tr(
                "server identity was not accepted; connection blocked",
                "未确认服务器身份，已阻止连接。",
            )
            .into());
        }
        self.add(&host, &key)?;
        eprintln!(
            "{} https://{host}.",
            tr("Trusted TLS identity for", "已信任此 TLS 身份")
        );
        Ok(())
    }
}

pub(crate) fn command(args: &[OsString]) -> Result<ExitCode> {
    let args = args
        .iter()
        .map(|arg| arg.to_str().ok_or("invalid server trust argument"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    match args.as_slice() {
        ["list"] => {
            for (host, key) in Store::from_env()?.load()?.servers {
                println!("{host} {key}");
            }
        }
        [action @ ("add" | "remove"), host, key] => {
            let host = explicit_authority(host)?;
            if !valid_fingerprint(key) {
                return Err("expected SHA256: followed by the unpadded Base64 SHA-256 TLS public-key fingerprint".into());
            }
            let store = Store::from_env()?;
            if *action == "add" {
                store.add(&host, key)?;
                println!("Trusted https://{host} {key}");
            } else {
                store.remove(&host, key)?;
                println!("Removed https://{host} {key}");
            }
        }
        _ => {
            eprintln!("{USAGE}");
            return Ok(ExitCode::from(2));
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn key(byte: u8) -> String {
        format!("SHA256:{}", BASE64_NOPAD.encode(&[byte; 32]))
    }

    struct Fixture(Store);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let directory = env::temp_dir().join(format!(
                "ssmcp-trust-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            Self(Store::at(directory).unwrap())
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.directory);
        }
    }

    #[test]
    fn authorities_bind_host_and_port_and_require_tls() {
        assert_eq!(
            authority(&Url::parse("https://EXAMPLE.com/tunnel/alice").unwrap()).unwrap(),
            "example.com:443"
        );
        assert_eq!(
            authority(&Url::parse("wss://example.com:8443/tunnel/bob").unwrap()).unwrap(),
            "example.com:8443"
        );
        assert_eq!(explicit_authority("[::1]:443").unwrap(), "[::1]:443");
        assert!(explicit_authority("example.com").is_err());
        assert!(explicit_authority("alice@example.com:443").is_err());
        assert!(explicit_authority("example.com:443/path").is_err());
        assert!(authority(&Url::parse("http://example.com/").unwrap()).is_err());
        assert!(authority(&Url::parse("ws://127.0.0.1/").unwrap()).is_err());
        assert!(valid_fingerprint(&key(1)));
        assert!(!valid_fingerprint("SHA256:any"));
        assert!(!valid_fingerprint(&(key(1) + "=")));
    }

    #[test]
    fn explicit_trust_is_idempotent_and_never_overwrites_a_changed_key() {
        let Fixture(store) = &Fixture::new();
        assert!(!store.matches("example.com:443", &key(1)).unwrap());
        store.add("example.com:443", &key(1)).unwrap();
        let saved = fs::read(&store.path).unwrap();
        store.add("example.com:443", &key(1)).unwrap();
        assert_eq!(fs::read(&store.path).unwrap(), saved);
        assert!(store.matches("example.com:443", &key(1)).unwrap());
        assert!(!store.matches("example.com:8443", &key(1)).unwrap());
        assert!(
            store
                .add("example.com:443", &key(2))
                .unwrap_err()
                .to_string()
                .contains("IDENTITY HAS CHANGED")
        );
        assert_eq!(fs::read(&store.path).unwrap(), saved);
        assert!(store.remove("example.com:443", &key(2)).is_err());
        store.remove("example.com:443", &key(1)).unwrap();
        assert!(!store.matches("example.com:443", &key(1)).unwrap());
    }

    #[test]
    fn concurrent_and_corrupt_trust_updates_fail_closed() {
        let Fixture(store) = &Fixture::new();
        let lock = store.lock().unwrap();
        // A concurrent subprocess spawn can inherit this open file description.
        // Retain a duplicate so the regression does not depend on fork timing.
        let inherited = lock.0.try_clone().unwrap();
        assert!(store.add("example.com:443", &key(1)).is_err());
        assert!(!store.path.exists());
        drop(lock);
        // Another first connection wins while this caller is awaiting confirmation.
        store.add("example.com:443", &key(2)).unwrap();
        drop(inherited);
        assert!(store.add("example.com:443", &key(1)).is_err());
        assert!(store.matches("example.com:443", &key(2)).unwrap());
        fs::write(&store.path, b"{broken").unwrap();
        assert!(store.load().is_err());
        assert!(store.add("example.com:443", &key(1)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn trust_files_are_private_and_symlinks_are_rejected() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
        let Fixture(store) = &Fixture::new();
        store.add("example.com:443", &key(1)).unwrap();
        assert_eq!(fs::metadata(&store.path).unwrap().mode() & 0o777, 0o600);
        fs::set_permissions(&store.path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(store.load().is_err());
        fs::remove_file(&store.path).unwrap();
        let target = store.directory.join("elsewhere");
        fs::write(&target, b"{}").unwrap();
        symlink(&target, &store.path).unwrap();
        assert!(store.load().is_err());
    }
}
