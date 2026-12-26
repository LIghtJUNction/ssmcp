use super::{lock, replace};
use crate::{
    Result,
    config::{
        Config,
        native::TemporaryFile,
        sources::{Snapshot, directory},
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const PREFIX: &str = "ssmcp-share-";
const TTL: u64 = 86_400;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    source: PathBuf,
    device: u64,
    inode: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    source: PathBuf,
    mode: String,
    temporary: TemporaryFile,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fragment {
    mounts: std::collections::BTreeMap<String, Entry>,
}
fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
fn nonce() -> Result<String> {
    let bytes = ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new())
        .map_err(|_| "cannot generate reference ID")?;
    Ok(data_encoding::HEXLOWER.encode(&bytes.expose()))
}
fn safe_name(path: &Path) -> String {
    let name = path.file_name().and_then(|v| v.to_str()).unwrap_or("file");
    // ASCII-only mount names, retain the extension and preserve Unicode via
    // a reversible UTF-8 byte encoding instead of losing the original name.
    let mut result = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b".-".contains(&byte) {
            result.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(&mut result, "_{byte:02X}");
        }
        if result.len() >= 120 {
            break;
        }
    }
    if result.is_empty() {
        result.push_str("file");
    }
    result
}
fn managed_id(path: &Path) -> Option<&str> {
    let id = path
        .file_name()?
        .to_str()?
        .strip_prefix(PREFIX)?
        .strip_suffix(".toml")?;
    (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
}
fn expired_fragment(path: &Path, contents: &str) -> bool {
    let Some(id) = managed_id(path) else {
        return false;
    };
    let Ok(doc) = toml::from_str::<Fragment>(contents) else {
        return false;
    };
    !doc.mounts.is_empty()
        && doc.mounts.iter().all(|(key, entry)| {
            key.starts_with(&format!("/shared-files/{id}-"))
                && entry.mode == "0400"
                && entry.temporary.expired()
        })
}
fn prune_locked(path: &Path) -> Result<()> {
    let snapshot = Snapshot::read(path)?;
    for (fragment, contents) in snapshot.fragments {
        if expired_fragment(&fragment, &contents) {
            match fs::remove_file(&fragment) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(())
}
pub(crate) fn prune(path: &Path) -> Result<()> {
    // Do not create a config directory or lock on ordinary publishers without
    // managed temporary references.
    if !directory(path).is_dir() {
        return Ok(());
    }
    if !Snapshot::read(path)?
        .fragments
        .iter()
        .any(|(p, t)| expired_fragment(p, t))
    {
        return Ok(());
    }
    let _lock = lock(path)?;
    prune_locked(path)
}

#[cfg(unix)]
pub(super) fn share(path: &Path, files: Vec<Request>) -> Result<serde_json::Value> {
    use std::os::unix::fs::MetadataExt as _;
    if files.is_empty() || files.len() > 32 {
        return Err("share between 1 and 32 local files".into());
    }
    let _lock = lock(path)?;
    prune_locked(path)?;
    let mut snapshot = Snapshot::read(path)?;
    let config = Config::parse_snapshot(path, &snapshot)?;
    let id = nonce()?;
    let expires_at = now()?.checked_add(TTL).ok_or("invalid clock")?;
    let mut mounts = std::collections::BTreeMap::new();
    let mut references = Vec::new();
    for (index, file) in files.into_iter().enumerate() {
        if !file.source.is_absolute() {
            return Err("an absolute file path is required".into());
        }
        let source = file.source.canonicalize()?;
        let metadata = fs::metadata(&source)?;
        if !metadata.is_file() || metadata.dev() != file.device || metadata.ino() != file.inode {
            return Err("shared file no longer matches the selected file".into());
        }
        let temporary = TemporaryFile {
            expires_at,
            device: file.device,
            inode: file.inode,
        };
        crate::config::native::NativeMount::open_temporary(&source, temporary)?;
        let alias = format!("/shared-files/{id}-{index}-{}", safe_name(&source));
        // Refuse an overlapping native root or shared-files mount instead of
        // reporting a reference that would be hidden by an existing capability.
        for spec in std::iter::once(&config.mounts).chain(config.hosts.values().map(|h| &h.mounts))
        {
            for (key, value) in spec {
                let canonical = crate::config::canonical_mount(key);
                if (canonical == "/" || canonical == "/shared-files")
                    && !value.get_ref().resource().is_empty()
                {
                    return Err("existing native or resource mount overlaps /shared-files".into());
                }
            }
        }
        let mut devices = std::collections::BTreeSet::new();
        if let Some(device) =
            crate::publisher_oauth::resolve_publisher_name(config.publisher_name.as_deref())?
        {
            devices.insert(device);
        }
        for target in config.background_targets() {
            let (_, host) = config.host(target)?;
            if let Some(device) =
                crate::publisher_oauth::resolve_publisher_name(host.publisher_name.as_deref())?
            {
                devices.insert(device);
            }
        }
        let mut paths: Vec<_> = devices
            .into_iter()
            .map(|device| format!("/_users/me/{device}{alias}"))
            .collect();
        if paths.is_empty() {
            paths.push(alias.clone());
        }
        references.push(serde_json::json!({"path":alias,"reference":paths[0],"references":paths}));
        mounts.insert(
            alias,
            Entry {
                source,
                mode: "0400".into(),
                temporary,
            },
        );
    }
    let fragment = directory(path).join(format!("{PREFIX}{id}.toml"));
    if fragment.exists() {
        return Err("temporary reference ID collision".into());
    }
    let contents = toml::to_string(&Fragment { mounts })?;
    snapshot
        .fragments
        .push((fragment.clone(), contents.clone()));
    Config::parse_snapshot(path, &snapshot)?;
    replace(&fragment, &contents)?;
    Ok(serde_json::json!({"expires_at":expires_at,"files":references}))
}

#[cfg(not(unix))]
pub(super) fn share(_: &Path, _: Vec<Request>) -> Result<serde_json::Value> {
    Err("temporary file references require Unix".into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    #[test]
    fn no_copy_share_identity_expiry_and_prune() {
        let dir = std::env::temp_dir().join(format!("ssmcp-temp-test-{}", nonce().unwrap()));
        fs::create_dir(&dir).unwrap();
        let config = dir.join("config.toml");
        fs::write(&config, "publisher_name = \"phone\"\n[background]\ntargets = [\"alice@one\", \"alice@two\"]\n[hosts.\"alice@two\"]\npublisher_name = \"my-phone\"\n").unwrap();
        let file = dir.join("a b.txt");
        fs::write(&file, "original").unwrap();
        let meta = fs::metadata(&file).unwrap();
        let req = || Request {
            source: file.clone(),
            device: meta.dev(),
            inode: meta.ino(),
        };
        let result = share(&config, vec![req()]).unwrap();
        let alias = result["files"][0]["path"].as_str().unwrap();
        assert!(alias.ends_with("a_20b.txt"));
        let paths = result["files"][0]["references"].as_array().unwrap();
        assert!(paths.contains(&serde_json::json!(format!("/_users/me/phone{alias}"))));
        assert!(paths.contains(&serde_json::json!(format!("/_users/me/my-phone{alias}"))));
        let snapshot = Snapshot::read(&config).unwrap();
        let (fragment, content) = &snapshot.fragments[0];
        let mut doc: Fragment = toml::from_str(content).unwrap();
        let entry = doc.mounts.get_mut(alias).unwrap();
        assert_eq!(entry.source, file.canonicalize().unwrap());
        let native =
            crate::config::native::NativeMount::open_temporary(&entry.source, entry.temporary)
                .unwrap();
        assert_eq!(native.read("").unwrap(), b"original");
        assert!(native.append("", b"no").is_err());
        assert!(native.export_reader("").is_err());
        fs::rename(&file, dir.join("old")).unwrap();
        fs::write(&file, "different").unwrap();
        assert!(native.read("").is_err());
        assert!(share(&config, vec![req()]).is_err());
        entry.temporary.expires_at = 0;
        assert!(
            crate::config::native::NativeMount::open_temporary(&entry.source, entry.temporary)
                .is_err()
        );
        fs::write(fragment, toml::to_string(&doc).unwrap()).unwrap();
        prune(&config).unwrap();
        assert!(!fragment.exists());
        assert_eq!(fs::read(&file).unwrap(), b"different");
        fs::remove_dir_all(dir).unwrap();
    }
}
