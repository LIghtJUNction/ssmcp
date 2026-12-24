//! Mount the same file namespace served by the SSMCP shell.

mod fuse;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use fuser::{BackgroundSession, MountOption};
use mcpfs_vfs::{FileKind, ShellSession};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex, MutexGuard},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::{Result, proxy::PublisherProxy};

static MOUNT_OWNER: Mutex<()> = Mutex::const_new(());
pub(super) const MAX_WRITE: usize = 256 * 1024;
const READ_CHUNK: usize = 256 * 1024;
const MAX_DESCRIPTOR: usize = 1024 * 1024;

pub(super) struct Service {
    stop: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl Service {
    pub(super) fn start(proxy: Arc<PublisherProxy>) -> Self {
        let stop = CancellationToken::new();
        let task = tokio::spawn(watch(proxy, stop.clone()));
        Self {
            stop,
            task: Some(task),
        }
    }

    pub(super) async fn shutdown(mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

async fn watch(proxy: Arc<PublisherProxy>, stop: CancellationToken) {
    let mut changes = proxy.mcpfs_changes();
    let mut mounted: Option<Mounted> = None;
    'configuration: loop {
        if let Some(previous) = mounted.take() {
            previous.shutdown().await;
        }
        let directory = changes.borrow_and_update().clone();
        if let Some(directory) = directory {
            let prepared = tokio::select! {
                biased;
                _ = stop.cancelled() => break,
                result = changes.changed() => {
                    if result.is_err() { return; }
                    continue 'configuration;
                }
                result = Prepared::new(&directory, Source::Local(proxy.clone())) => result,
            };
            // A blocking FUSE mount cannot be cancelled safely halfway through.
            let result = match prepared {
                Ok(prepared) => prepared.mount().await,
                Err(error) => Err(error),
            };
            match result {
                Ok(next) => {
                    eprintln!("ssmcp: filesystem mounted at {}", next.directory.display());
                    mounted = Some(next);
                }
                Err(error) => eprintln!("ssmcp: filesystem {}: {error}", directory.display()),
            }
        }
        let mut health = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                biased;
                _ = stop.cancelled() => {
                    if let Some(previous) = mounted.take() {
                        previous.shutdown().await;
                    }
                    return;
                }
                result = changes.changed() => {
                    if result.is_err() { return; }
                    break;
                }
                _ = health.tick(), if mounted.is_some() => {
                    if mounted.as_ref().is_some_and(Mounted::finished) {
                        let previous = mounted.take().expect("mounted filesystem");
                        eprintln!("ssmcp: filesystem unmounted from {}; reload configuration to mount again", previous.directory.display());
                        previous.shutdown().await;
                    }
                }
            }
        }
    }
}

/// Mount locally without starting a publisher connection or requiring a login.
pub(super) async fn mount_local(directory: &Path, proxy: Arc<PublisherProxy>) -> Result<Mounted> {
    Prepared::new(directory, Source::Local(proxy))
        .await?
        .mount()
        .await
}

/// Mount an authenticated remote shell. A publish credential is never reused.
pub(super) async fn mount_remote(
    directory: &Path,
    endpoint: &str,
    token_env: &str,
) -> Result<Mounted> {
    let remote = remote_session(endpoint, token_env).await?;
    Prepared::new(directory, Source::Remote(remote))
        .await?
        .mount()
        .await
}

/// Explicit opt-in readonly FHS mount. Never redirect a failed negotiation
/// to the ordinary legacy tree.
pub(super) async fn mount_remote_fhs(
    directory: &Path,
    endpoint: &str,
    token_env: &str,
) -> Result<Mounted> {
    let remote = remote_session(endpoint, token_env).await?;
    let discovery = tokio::time::timeout(Duration::from_secs(10), remote.command("layout")).await;
    let compatible =
        discovery.is_ok_and(|result| result.is_ok_and(|reply| supports_fhs_mount(&reply)));
    if !compatible {
        let _ = tokio::time::timeout(Duration::from_secs(5), remote.shutdown()).await;
        return Err("receiver has not negotiated the read-only FHS mount capability".into());
    }
    Prepared::new(directory, Source::RemoteFhs(remote))
        .await?
        .mount()
        .await
}

fn supports_fhs_mount(reply: &Value) -> bool {
    let cap = &reply["structuredContent"];
    let projection = &cap["read_only_projection"];
    reply["isError"] != true
        && cap["schema"] == 1
        && projection["schema"] == 1
        && projection["envelope"] == "layout read"
        && projection["mount_read_only"] == true
        && projection["views"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item == "fhs"))
        && projection["operations"].as_array().is_some_and(|items| {
            ["ls", "stat", "read"]
                .iter()
                .all(|op| items.iter().any(|item| item == op))
        })
}

/// Run one command without publishing a device or mounting a filesystem.
pub(super) async fn remote_command(
    endpoint: &str,
    token_env: &str,
    command: &str,
) -> Result<Value> {
    let remote = remote_session(endpoint, token_env).await?;
    let result = remote.command(command).await.map_err(|error| {
        crate::Error::from(format!("remote filesystem command failed: {error:#}"))
    });
    // Cleanup cannot cause an already dispatched command to be replayed.
    let _ = tokio::time::timeout(Duration::from_secs(5), remote.shutdown()).await;
    result
}

async fn remote_session(endpoint: &str, token_env: &str) -> Result<ShellSession> {
    if token_env.is_empty() || token_env.contains(['=', '\0']) {
        return Err("--token-env requires an environment variable name".into());
    }
    let token = std::env::var(token_env)
        .map_err(|_| format!("MCP authorization token is missing from {token_env}"))?;
    let _ = rustls::crypto::ring::default_provider().install_default();
    ShellSession::connect(endpoint, &token)
        .await
        .map_err(|error| format!("remote filesystem connection failed: {error:#}").into())
}

#[cfg(test)]
type TestSource = Arc<dyn Fn(&str) -> std::result::Result<Value, i32> + Send + Sync>;

enum Source {
    Local(Arc<PublisherProxy>),
    Remote(ShellSession),
    RemoteFhs(ShellSession),
    #[cfg(test)]
    Test(TestSource),
}

pub(super) struct Namespace {
    source: Source,
    helper: PathBuf,
    mounted: SystemTime,
}

#[derive(Clone)]
pub(super) struct Metadata {
    pub path: String,
    pub kind: FileKind,
    pub mode: u16,
    pub size: u64,
    pub size_known: bool,
    pub modified: SystemTime,
    /// Only virtual executable files have a descriptor. Native bytes stay native.
    pub descriptor: Option<Value>,
    pub virtual_executable: bool,
}

impl Metadata {
    fn parse(path: &str, value: &Value, mounted: SystemTime) -> std::result::Result<Self, i32> {
        let kind = match value["kind"].as_str() {
            Some("file") => FileKind::File,
            Some("directory") => FileKind::Directory,
            _ => return Err(libc::EIO),
        };
        let mode = value["mode"]
            .as_str()
            .and_then(|mode| u16::from_str_radix(mode, 8).ok())
            .filter(|mode| mode & !0o7777 == 0)
            .ok_or(libc::EIO)?;
        // Metadata identifies the representation, never authorizes reading its schema.
        let virtual_executable =
            kind == FileKind::File && value["mimeType"] == "application/vnd.ssmcp.executable+json";
        let modified = value
            .get("modified_at")
            .or_else(|| value.get("modifiedAt"))
            .and_then(Value::as_u64)
            .and_then(|seconds| UNIX_EPOCH.checked_add(Duration::from_secs(seconds)))
            .unwrap_or(mounted);
        Ok(Self {
            path: path.into(),
            kind,
            // Generated invocation scripts have no writable representation.
            mode: if virtual_executable {
                mode & !0o222
            } else {
                mode
            },
            size: value["size"].as_u64().unwrap_or(0),
            size_known: value["size"].as_u64().is_some(),
            modified,
            descriptor: None,
            virtual_executable,
        })
    }
}

impl Namespace {
    fn readonly_layout(&self) -> bool {
        matches!(self.source, Source::RemoteFhs(_))
    }

    fn parse_metadata(&self, path: &str, value: &Value) -> std::result::Result<Metadata, i32> {
        let mut metadata = Metadata::parse(path, value, self.mounted)?;
        if self.readonly_layout() {
            metadata.mode &= !0o222;
            if metadata.kind == FileKind::File {
                // No generated invocation scripts or execute permission in the
                // read-only projection; authorized descriptor bytes stay bytes.
                metadata.mode &= !0o111;
                metadata.virtual_executable = false;
                metadata.descriptor = None;
            }
        }
        Ok(metadata)
    }

    async fn raw(&self, command: &str) -> std::result::Result<Value, i32> {
        match &self.source {
            #[cfg(test)]
            Source::Test(operation) => operation(command),
            Source::Local(proxy) => proxy.filesystem(command).await.map_err(|error| {
                eprintln!("ssmcp: filesystem: {error}");
                message_errno(&error.to_string())
            }),
            Source::RemoteFhs(_) => Err(libc::ENOTSUP),
            Source::Remote(remote) => remote.command(command).await.map_err(|error| {
                eprintln!("ssmcp: remote filesystem: {error:#}");
                libc::EIO
            }),
        }
    }

    async fn operation(&self, verb: &str, arguments: Value) -> std::result::Result<Value, i32> {
        if let Source::RemoteFhs(remote) = &self.source {
            if !matches!(verb, "stat" | "ls" | "read") {
                return Err(libc::EROFS);
            }
            let expected = arguments["path"].as_str().ok_or(libc::EINVAL)?;
            let mut envelope = arguments.as_object().cloned().ok_or(libc::EINVAL)?;
            envelope.insert("schema".into(), json!(1));
            envelope.insert("view".into(), json!("fhs"));
            envelope.insert("op".into(), json!(verb));
            let result = remote
                .command(&format!("layout read {}", Value::Object(envelope)))
                .await
                .map_err(|_| libc::EIO)?;
            if result["isError"] == true {
                return Err(result_errno(&result));
            }
            let value = result.get("structuredContent").cloned().ok_or(libc::EIO)?;
            if value["path"] != expected {
                return Err(libc::EIO);
            }
            return Ok(value);
        }
        let result = self.raw(&format!("{verb} {arguments}")).await?;
        if result["isError"] == true {
            return Err(result_errno(&result));
        }
        result.get("structuredContent").cloned().ok_or(libc::EIO)
    }

    pub(super) async fn stat(&self, path: &str) -> std::result::Result<Metadata, i32> {
        let value = self.operation("stat", json!({"path": path})).await?;
        let mut metadata = self.parse_metadata(path, &value)?;
        if metadata.virtual_executable && metadata.mode & 0o400 != 0 {
            // Read goes through the same source and receiver r check as file content.
            metadata.descriptor = Some(self.descriptor(path, metadata.size).await?);
        }
        Ok(metadata)
    }

    async fn descriptor(&self, path: &str, size: u64) -> std::result::Result<Value, i32> {
        if size > MAX_DESCRIPTOR as u64 {
            return Err(libc::EFBIG);
        }
        let mut bytes = Vec::with_capacity(size as usize);
        loop {
            let offset = bytes.len() as u64;
            let limit = (MAX_DESCRIPTOR - bytes.len()).min(READ_CHUNK);
            if limit == 0 {
                return Err(libc::EFBIG);
            }
            let value = self
                .operation(
                    "read",
                    json!({
                        "path":path, "encoding":"base64", "offset":offset, "limit":limit,
                    }),
                )
                .await?;
            let part = decode_read(&value, offset, limit)?;
            let empty = part.is_empty();
            bytes.extend_from_slice(&part);
            if value["eof"] == true {
                break;
            }
            if empty {
                return Err(libc::EIO);
            }
        }
        let descriptor: Value = serde_json::from_slice(&bytes).map_err(|_| libc::EIO)?;
        if !descriptor.is_object() || !descriptor["inputSchema"].is_object() {
            return Err(libc::EIO);
        }
        Ok(descriptor)
    }

    pub(super) async fn list(&self, path: &str) -> std::result::Result<Vec<Metadata>, i32> {
        let value = self.operation("ls", json!({"path": path})).await?;
        if value["kind"] == "file" {
            return Err(libc::ENOTDIR);
        }
        let entries = value["entries"].as_array().ok_or(libc::EIO)?;
        if entries.len() > 65_536 {
            return Err(libc::EOVERFLOW);
        }
        let mut names = std::collections::HashSet::new();
        let mut result = Vec::with_capacity(entries.len());
        for entry in entries {
            let name = entry["name"].as_str().ok_or(libc::EIO)?;
            let child = child_path(path, name)?;
            if !names.insert(name) {
                return Err(libc::EIO);
            }
            if self.readonly_layout() && entry["path"] != child {
                return Err(libc::EIO);
            }
            result.push(self.parse_metadata(&child, entry)?);
        }
        result.sort_unstable_by(|left, right| left.path.cmp(&right.path));
        Ok(result)
    }

    pub(super) fn script(&self, metadata: &Metadata) -> Option<Vec<u8>> {
        metadata
            .descriptor
            .as_ref()
            .map(|descriptor| mcpfs_vfs::tool_script(&self.helper, &metadata.path, descriptor))
    }

    pub(super) async fn read(
        &self,
        path: &str,
        offset: u64,
        size: usize,
    ) -> std::result::Result<Vec<u8>, i32> {
        if size == 0 {
            return Ok(Vec::new());
        }
        let limit = size.min(READ_CHUNK);
        let value = self
            .operation(
                "read",
                json!({
                    "path": path, "encoding": "base64", "offset": offset, "limit": limit,
                }),
            )
            .await?;
        decode_read(&value, offset, limit)
    }

    pub(super) async fn snapshot(&self, metadata: &Metadata) -> std::result::Result<Vec<u8>, i32> {
        if metadata.size > MAX_WRITE as u64 {
            return Err(libc::EFBIG);
        }
        let mut bytes = Vec::with_capacity(metadata.size as usize);
        while bytes.len() < MAX_WRITE {
            let part = self
                .read(&metadata.path, bytes.len() as u64, MAX_WRITE - bytes.len())
                .await?;
            if part.is_empty() {
                return Ok(bytes);
            }
            bytes.extend_from_slice(&part);
        }
        // A file may have grown since stat. Do not silently truncate it.
        if !self
            .read(&metadata.path, bytes.len() as u64, 1)
            .await?
            .is_empty()
        {
            return Err(libc::EFBIG);
        }
        Ok(bytes)
    }

    pub(super) async fn write(
        &self,
        verb: &str,
        path: &str,
        bytes: &[u8],
    ) -> std::result::Result<(), i32> {
        if bytes.len() > MAX_WRITE {
            return Err(libc::EFBIG);
        }
        self.operation(
            verb,
            json!({"path": path, "base64": data_encoding::BASE64.encode(bytes)}),
        )
        .await
        .map(|_| ())
    }

    pub(super) async fn chmod(&self, path: &str, mode: u32) -> std::result::Result<(), i32> {
        self.operation(
            "chmod",
            json!({"path": path, "mode": format!("{:04o}", mode & 0o7777)}),
        )
        .await
        .map(|_| ())
    }

    pub(super) async fn execute(
        &self,
        path: &str,
        args: serde_json::Map<String, Value>,
    ) -> std::result::Result<Value, i32> {
        if self.readonly_layout() {
            return Err(libc::ENOTSUP);
        }
        self.raw(&format!("exec {}", json!({"path": path, "args": args})))
            .await
    }

    async fn shutdown(&self) {
        if let Source::Remote(remote) | Source::RemoteFhs(remote) = &self.source {
            match tokio::time::timeout(Duration::from_secs(5), remote.shutdown()).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("ssmcp: remote filesystem cleanup: {error:#}"),
                Err(_) => eprintln!("ssmcp: remote filesystem cleanup timed out"),
            }
        }
    }
}

pub(super) fn child_path(parent: &str, name: &str) -> std::result::Result<String, i32> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\0'])
        || name.len() > 255
    {
        return Err(libc::EINVAL);
    }
    Ok(if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    })
}

fn decode_read(value: &Value, offset: u64, limit: usize) -> std::result::Result<Vec<u8>, i32> {
    let encoded = value["base64"].as_str().ok_or(libc::EIO)?;
    if encoded.len() > limit.div_ceil(3) * 4 {
        return Err(libc::EIO);
    }
    let bytes = data_encoding::BASE64
        .decode(encoded.as_bytes())
        .map_err(|_| libc::EIO)?;
    if bytes.len() > limit
        || value["offset"]
            .as_u64()
            .is_some_and(|actual| actual != offset)
    {
        return Err(libc::EIO);
    }
    Ok(bytes)
}

fn result_errno(result: &Value) -> i32 {
    if let Some(errno) = result["structuredContent"]["errno"]
        .as_i64()
        .filter(|errno| (1..=4095).contains(errno))
    {
        return errno as i32;
    }
    let message = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|content| content["text"].as_str())
        .collect::<Vec<_>>()
        .join(" ");
    message_errno(&message)
}

fn message_errno(message: &str) -> i32 {
    let message = message.to_ascii_lowercase();
    if message.contains("permission")
        || message.contains("access denied")
        || message.contains("not authorized")
    {
        libc::EACCES
    } else if message.contains("read-only") || message.contains("read only") {
        libc::EROFS
    } else if message.contains("not a directory") {
        libc::ENOTDIR
    } else if message.contains("is a directory") || message.contains("not a file") {
        libc::EISDIR
    } else if message.contains("already exists") {
        libc::EEXIST
    } else if message.contains("not found") || message.contains("no such file") {
        libc::ENOENT
    } else if message.contains("too large")
        || message.contains("exceeds")
        || message.contains("256 kib")
    {
        libc::EFBIG
    } else if message.contains("unsupported") || message.contains("unknown command") {
        libc::ENOTSUP
    } else if message.contains("invalid") {
        libc::EINVAL
    } else {
        libc::EIO
    }
}

struct Prepared {
    directory: PathBuf,
    mount: fuse::Mount,
    namespace: Arc<Namespace>,
    owner: MutexGuard<'static, ()>,
}

struct MountedFilesystem {
    // Unmount before allowing another configured target to take ownership.
    session: BackgroundSession,
    owner: MutexGuard<'static, ()>,
}

pub(super) struct Mounted {
    directory: PathBuf,
    filesystem: Option<MountedFilesystem>,
    namespace: Arc<Namespace>,
}

impl Prepared {
    async fn new(directory: &Path, source: Source) -> Result<Self> {
        let owner = MOUNT_OWNER.lock().await;
        let directory = prepare_directory(directory)?;
        let namespace = Arc::new(Namespace {
            source,
            helper: std::env::current_exe()?,
            mounted: SystemTime::now(),
        });
        let root = namespace
            .stat("/")
            .await
            .map_err(std::io::Error::from_raw_os_error)?;
        if root.kind != FileKind::Directory {
            return Err("filesystem root must be a directory".into());
        }
        let mount = fuse::Mount::new(namespace.clone(), tokio::runtime::Handle::current());
        Ok(Self {
            directory,
            mount,
            namespace,
            owner,
        })
    }

    async fn mount(self) -> Result<Mounted> {
        let Self {
            directory,
            mount,
            namespace,
            owner,
        } = self;
        let mountpoint = directory.clone();
        let readonly = namespace.readonly_layout();
        let filesystem = tokio::task::spawn_blocking(move || {
            let mut options = vec![
                MountOption::FSName("ssmcp".into()),
                MountOption::DefaultPermissions,
                MountOption::NoDev,
                MountOption::NoSuid,
            ];
            if readonly {
                options.push(MountOption::RO);
                options.push(MountOption::NoExec);
            } else {
                options.push(MountOption::Exec);
            }
            fuser::spawn_mount2(mount, mountpoint, &options)
                .map(|session| MountedFilesystem { session, owner })
        })
        .await?;
        match filesystem {
            Ok(filesystem) => Ok(Mounted {
                directory,
                filesystem: Some(filesystem),
                namespace,
            }),
            Err(error) => {
                namespace.shutdown().await;
                Err(
                    format!("FUSE mount failed (requires /dev/fuse and fusermount3): {error}")
                        .into(),
                )
            }
        }
    }
}

impl Mounted {
    pub(super) fn finished(&self) -> bool {
        self.filesystem
            .as_ref()
            .is_some_and(|filesystem| filesystem.session.guard.is_finished())
    }

    pub(super) fn directory(&self) -> &Path {
        &self.directory
    }

    pub(super) async fn shutdown(mut self) {
        if let Some(filesystem) = self.filesystem.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let MountedFilesystem { session, owner } = filesystem;
                session.join();
                drop(owner);
            })
            .await;
        }
        self.namespace.shutdown().await;
    }
}

fn prepare_directory(directory: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    match std::fs::symlink_metadata(directory) {
        Ok(metadata) if !metadata.is_dir() => {
            return Err("mount directory must be a directory, not a file or symlink".into());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory)?;
        }
        Err(error) => return Err(error.into()),
    }
    let directory = directory.canonicalize()?;
    let escaped = directory
        .to_string_lossy()
        .replace('\\', "\\134")
        .replace(' ', "\\040")
        .replace('\t', "\\011")
        .replace('\n', "\\012");
    if std::fs::read_to_string("/proc/self/mountinfo")?
        .lines()
        .any(|line| line.split_whitespace().nth(4) == Some(escaped.as_str()))
    {
        return Err("mount directory is already mounted".into());
    }
    if std::fs::read_dir(&directory)?.next().transpose()?.is_some() {
        return Err("mount directory must be empty; existing files are preserved".into());
    }
    Ok(directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fhs_mount_requires_exact_positive_capability() {
        let valid = json!({"structuredContent":{"schema":1,"read_only_projection":{
            "schema":1,"envelope":"layout read","views":["fhs"],"operations":["ls","stat","read"],
            "mount_read_only":true
        }}});
        assert!(supports_fhs_mount(&valid));
        for missing in [
            "mount_read_only",
            "operations",
            "views",
            "schema",
            "envelope",
        ] {
            let mut bad = valid.clone();
            bad["structuredContent"]["read_only_projection"]
                .as_object_mut()
                .unwrap()
                .remove(missing);
            assert!(!supports_fhs_mount(&bad), "{missing}");
        }
        let mut denied = valid;
        denied["isError"] = json!(true);
        assert!(!supports_fhs_mount(&denied));
    }

    #[test]
    fn remote_names_cannot_change_the_requested_directory() {
        for name in ["", ".", "..", "a/b", "a\0b"] {
            assert!(child_path("/docs", name).is_err());
        }
        assert_eq!(
            child_path("/docs", "space name").unwrap(),
            "/docs/space name"
        );
        assert_eq!(child_path("/", "tools").unwrap(), "/tools");
    }

    #[tokio::test]
    async fn executable_schema_requires_a_separate_authorized_read() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let reads = Arc::new(AtomicUsize::new(0));
        let calls = reads.clone();
        let namespace = Namespace {
            source: Source::Test(Arc::new(move |command| {
                if command.starts_with("stat ") {
                    let mode = if command.contains("only-x") {
                        "0100"
                    } else {
                        "0500"
                    };
                    return Ok(json!({"structuredContent":{
                        "path":"/tool", "kind":"file", "mode":mode,
                        "mimeType":"application/vnd.ssmcp.executable+json",
                        "inputSchema":{"hidden":"must never come from stat"}
                    }}));
                }
                assert!(command.starts_with("read "));
                calls.fetch_add(1, Ordering::SeqCst);
                if command.contains("denied") {
                    return Err(libc::EACCES);
                }
                let bytes = br#"{"name":"tool","description":"read-authorized","inputSchema":{"type":"object"}}"#;
                Ok(json!({"structuredContent":{
                    "base64":data_encoding::BASE64.encode(bytes),
                    "offset":0, "size":bytes.len(), "eof":true
                }}))
            })),
            helper: "/ssmcp".into(),
            mounted: UNIX_EPOCH,
        };
        let executable = namespace.stat("/only-x").await.unwrap();
        assert!(executable.virtual_executable);
        assert!(executable.descriptor.is_none());
        assert!(namespace.script(&executable).is_none());
        assert_eq!(reads.load(Ordering::SeqCst), 0);
        let readable = namespace.stat("/readable").await.unwrap();
        assert_eq!(
            readable.descriptor.as_ref().unwrap()["description"],
            "read-authorized"
        );
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert!(matches!(namespace.stat("/denied").await, Err(libc::EACCES)));
    }

    #[test]
    fn native_executable_bytes_are_not_replaced_by_tool_scripts() {
        let native = Metadata::parse(
            "/bin/run",
            &json!({"kind":"file", "mode":"0755", "size":73}),
            UNIX_EPOCH,
        )
        .unwrap();
        assert!(native.descriptor.is_none());
        assert_eq!(native.mode, 0o755);
        assert_eq!(native.size, 73);
        let tool = Metadata::parse(
            "/mcp/run",
            &json!({"kind":"file", "mode":"0755", "mimeType":"application/vnd.ssmcp.executable+json"}),
            UNIX_EPOCH,
        )
        .unwrap();
        assert!(tool.virtual_executable);
        assert!(tool.descriptor.is_none());
        assert_eq!(tool.mode, 0o555);
    }
}
