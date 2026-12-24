// Copyright 2026 OpenAI. SPDX-License-Identifier: Apache-2.0
// Uses the executable-file and ioctl interfaces from OpenAI mcpfs.
// License and notice: vendor/mcpfs/LICENSE and vendor/mcpfs/NOTICE.

use std::{
    collections::HashMap,
    ffi::OsStr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use fuser::{
    FileAttr, FileType, Filesystem, ReplyAttr, ReplyCreate, ReplyData, ReplyDirectory, ReplyEmpty,
    ReplyEntry, ReplyIoctl, ReplyOpen, ReplyWrite, ReplyXattr, Request, TimeOrNow,
};
use mcpfs_ioctl::{Ioctls, Prepared, ToolFilesystem};
use mcpfs_vfs::{FileKind, FsError, ToolOutput, ToolStatus};
use serde_json::{Map, Value};
use tokio::{
    runtime::Handle,
    sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore},
};

use super::{MAX_WRITE, Metadata, Namespace, child_path};

const ROOT: u64 = 1;
const TTL: Duration = Duration::ZERO;
const MAX_NODES: usize = 262_144;
const MAX_HANDLES: usize = 256;

pub(crate) struct Mount {
    files: Arc<Files>,
    ioctls: Arc<Ioctls>,
    runtime: Handle,
}

struct Nodes {
    paths: HashMap<u64, String>,
    inodes: HashMap<String, u64>,
    next: u64,
}

impl Default for Nodes {
    fn default() -> Self {
        Self {
            paths: HashMap::from([(ROOT, "/".into())]),
            inodes: HashMap::from([("/".into(), ROOT)]),
            next: ROOT + 1,
        }
    }
}

struct Files {
    namespace: Arc<Namespace>,
    nodes: Mutex<Nodes>,
    handles: Mutex<HashMap<u64, Arc<OpenFile>>>,
    available: Arc<Semaphore>,
    next_handle: AtomicU64,
    uid: u32,
    gid: u32,
}

struct OpenFile {
    ino: u64,
    path: String,
    readable: bool,
    writable: bool,
    executable: bool,
    size_known: bool,
    append: bool,
    synchronous: bool,
    script: Option<Arc<[u8]>>,
    write: AsyncMutex<WriteBuffer>,
    _permit: OwnedSemaphorePermit,
}

struct WriteBuffer {
    bytes: Vec<u8>,
    base_size: u64,
    dirty: bool,
    /// An uncertain remote write is never automatically replayed on release.
    failure: Option<i32>,
}

impl Mount {
    pub(crate) fn new(namespace: Arc<Namespace>, runtime: Handle) -> Self {
        Self {
            files: Arc::new(Files {
                namespace,
                nodes: Mutex::default(),
                handles: Mutex::default(),
                available: Arc::new(Semaphore::new(MAX_HANDLES)),
                next_handle: AtomicU64::new(1),
                uid: nix::unistd::geteuid().as_raw(),
                gid: nix::unistd::getegid().as_raw(),
            }),
            ioctls: Arc::new(Ioctls::with_byte_limit(64 * 1024 * 1024)),
            runtime,
        }
    }
}

fn file_type(kind: FileKind) -> FileType {
    match kind {
        FileKind::Directory => FileType::Directory,
        FileKind::File => FileType::RegularFile,
    }
}

// FHS is a remote, explicitly read-only, noexec namespace. Keep each new
// kernel read on the existing server authorization boundary rather than
// serving cached pages after a grant changes. Bytes previously delivered to
// an application cannot be recalled. Other mounts retain existing mmap
// behavior (notably native executables) and their existing cache policy.
fn open_data_flags(readonly_fhs: bool, cache_eligible: bool) -> u32 {
    if readonly_fhs || !cache_eligible {
        fuser::consts::FOPEN_DIRECT_IO
    } else {
        0
    }
}

impl Files {
    fn inode(&self, path: &str) -> Result<u64, i32> {
        let mut nodes = self.nodes.lock().unwrap();
        if let Some(ino) = nodes.inodes.get(path) {
            return Ok(*ino);
        }
        if nodes.paths.len() >= MAX_NODES {
            return Err(libc::ENOSPC);
        }
        let ino = nodes.next;
        nodes.next += 1;
        nodes.paths.insert(ino, path.into());
        nodes.inodes.insert(path.into(), ino);
        Ok(ino)
    }

    fn path(&self, ino: u64) -> Result<String, i32> {
        self.nodes
            .lock()
            .unwrap()
            .paths
            .get(&ino)
            .cloned()
            .ok_or(libc::ENOENT)
    }

    fn child(&self, parent: u64, name: &OsStr) -> Result<String, i32> {
        let parent = self.path(parent)?;
        match name.to_str().ok_or(libc::EINVAL)? {
            "." => Ok(parent),
            ".." => Ok(parent_path(&parent).into()),
            name => child_path(&parent, name),
        }
    }

    fn handle(&self, ino: u64, fh: u64) -> Result<Arc<OpenFile>, i32> {
        self.handles
            .lock()
            .unwrap()
            .get(&fh)
            .filter(|file| file.ino == ino)
            .cloned()
            .ok_or(libc::EBADF)
    }

    fn open_flags(&self, ino: u64, fh: u64) -> u32 {
        let cache_eligible = self
            .handle(ino, fh)
            .is_ok_and(|file| !file.writable && file.script.is_none() && file.size_known);
        open_data_flags(self.namespace.readonly_layout(), cache_eligible)
    }

    fn file_attr(&self, ino: u64, metadata: &Metadata, size: u64) -> FileAttr {
        FileAttr {
            ino,
            size,
            blocks: size.div_ceil(512),
            atime: metadata.modified,
            mtime: metadata.modified,
            ctime: metadata.modified,
            crtime: metadata.modified,
            kind: file_type(metadata.kind),
            perm: metadata.mode,
            nlink: if metadata.kind == FileKind::Directory {
                2
            } else {
                1
            },
            uid: self.uid,
            gid: self.gid,
            rdev: 0,
            blksize: 4096,
            flags: 0,
        }
    }

    async fn attr(&self, ino: u64, fh: Option<u64>) -> Result<FileAttr, i32> {
        let path = self.path(ino)?;
        let metadata = self.namespace.stat(&path).await?;
        let mut size = self
            .namespace
            .script(&metadata)
            .map_or(metadata.size, |bytes| bytes.len() as u64);
        if let Some(fh) = fh {
            let file = self.handle(ino, fh)?;
            if file.writable {
                let write = file.write.lock().await;
                size = if file.append {
                    metadata.size.saturating_add(write.bytes.len() as u64)
                } else {
                    write.bytes.len() as u64
                };
            }
        }
        Ok(self.file_attr(ino, &metadata, size))
    }

    async fn open(&self, ino: u64, flags: i32) -> Result<u64, i32> {
        let permit = self
            .available
            .clone()
            .try_acquire_owned()
            .map_err(|_| libc::EMFILE)?;
        let path = self.path(ino)?;
        let metadata = self.namespace.stat(&path).await?;
        if metadata.kind != FileKind::File {
            return Err(libc::EISDIR);
        }
        let readable = flags & libc::O_ACCMODE != libc::O_WRONLY;
        let writable = flags & libc::O_ACCMODE != libc::O_RDONLY;
        if (readable && metadata.mode & 0o400 == 0) || (writable && metadata.mode & 0o200 == 0) {
            return Err(libc::EACCES);
        }
        let script = self.namespace.script(&metadata).map(Arc::<[u8]>::from);
        if writable && script.is_some() {
            return Err(libc::EROFS);
        }
        let append = writable && flags & libc::O_APPEND != 0;
        let truncate = writable && flags & libc::O_TRUNC != 0;
        let bytes = if writable && !append && !truncate {
            self.namespace.snapshot(&metadata).await?
        } else {
            Vec::new()
        };
        let file = Arc::new(OpenFile {
            ino,
            path,
            readable,
            writable,
            executable: metadata.mode & 0o100 != 0,
            size_known: metadata.size_known,
            append,
            synchronous: flags & (libc::O_SYNC | libc::O_DSYNC) != 0,
            script,
            write: AsyncMutex::new(WriteBuffer {
                bytes,
                base_size: metadata.size,
                dirty: truncate,
                failure: None,
            }),
            _permit: permit,
        });
        // O_TRUNC is itself a visible filesystem operation, even before write.
        if truncate {
            if append {
                self.namespace.write("write", &file.path, &[]).await?;
                let mut write = file.write.lock().await;
                write.dirty = false;
                write.base_size = 0;
            } else {
                self.commit(&file).await?;
            }
        }
        let fh = self.next_handle.fetch_add(1, Ordering::Relaxed);
        self.handles.lock().unwrap().insert(fh, file);
        Ok(fh)
    }

    async fn read(&self, ino: u64, fh: u64, offset: u64, size: usize) -> Result<Vec<u8>, i32> {
        let file = self.handle(ino, fh)?;
        if !file.readable {
            return Err(libc::EBADF);
        }
        if let Some(script) = &file.script {
            return Ok(slice(script, offset, size));
        }
        if file.writable && !file.append {
            let write = file.write.lock().await;
            if let Some(error) = write.failure {
                return Err(error);
            }
            return Ok(slice(&write.bytes, offset, size));
        }
        // Reading an append handle observes its own buffered appends and all
        // other writers. The append is dispatched once, never on a retry.
        if file.append {
            self.commit(&file).await?;
        }
        // A cached FUSE read must fill the requested range up to EOF. Shell
        // reads are bounded to 256 KiB, so a larger kernel read uses chunks.
        let mut bytes = Vec::with_capacity(size);
        while bytes.len() < size {
            let next = offset.checked_add(bytes.len() as u64).ok_or(libc::EINVAL)?;
            let part = self
                .namespace
                .read(&file.path, next, size - bytes.len())
                .await?;
            if part.is_empty() {
                break;
            }
            bytes.extend_from_slice(&part);
        }
        Ok(bytes)
    }

    async fn write(&self, ino: u64, fh: u64, offset: u64, data: &[u8]) -> Result<(), i32> {
        let file = self.handle(ino, fh)?;
        if !file.writable {
            return Err(libc::EBADF);
        }
        {
            let mut write = file.write.lock().await;
            if let Some(error) = write.failure {
                return Err(error);
            }
            let offset = if file.append {
                write.bytes.len()
            } else {
                usize::try_from(offset).map_err(|_| libc::EFBIG)?
            };
            if let Err(error) = write_bytes(&mut write.bytes, offset, data) {
                write.failure = Some(error);
                return Err(error);
            }
            write.dirty = true;
        }
        if file.synchronous {
            self.commit(&file).await?;
        }
        Ok(())
    }

    async fn commit(&self, file: &OpenFile) -> Result<(), i32> {
        if !file.writable {
            return Ok(());
        }
        let mut write = file.write.lock().await;
        if let Some(error) = write.failure {
            return Err(error);
        }
        if !write.dirty {
            return Ok(());
        }
        let verb = if file.append { "append" } else { "write" };
        if let Err(error) = self.namespace.write(verb, &file.path, &write.bytes).await {
            write.failure = Some(error);
            return Err(error);
        }
        if file.append {
            write.base_size = write.base_size.saturating_add(write.bytes.len() as u64);
            write.bytes.clear();
        }
        write.dirty = false;
        Ok(())
    }

    async fn flush(&self, ino: u64, fh: u64) -> Result<(), i32> {
        let file = self.handle(ino, fh)?;
        self.commit(&file).await
    }

    async fn truncate(&self, ino: u64, fh: Option<u64>, size: u64) -> Result<(), i32> {
        let size = usize::try_from(size).map_err(|_| libc::EFBIG)?;
        if size > MAX_WRITE {
            return Err(libc::EFBIG);
        }
        if let Some(fh) = fh {
            let file = self.handle(ino, fh)?;
            if !file.writable {
                return Err(libc::EBADF);
            }
            if !file.append {
                {
                    let mut write = file.write.lock().await;
                    if let Some(error) = write.failure {
                        return Err(error);
                    }
                    write.bytes.resize(size, 0);
                    write.dirty = true;
                }
                return self.commit(&file).await;
            }
            self.commit(&file).await?;
        }
        let path = self.path(ino)?;
        let metadata = self.namespace.stat(&path).await?;
        if metadata.kind != FileKind::File {
            return Err(libc::EISDIR);
        }
        if metadata.descriptor.is_some() {
            return Err(libc::EROFS);
        }
        if metadata.mode & 0o200 == 0 {
            return Err(libc::EACCES);
        }
        let mut bytes = if size == 0 {
            Vec::new()
        } else {
            self.namespace.snapshot(&metadata).await?
        };
        bytes.resize(size, 0);
        self.namespace.write("write", &path, &bytes).await?;
        if let Some(fh) = fh {
            let file = self.handle(ino, fh)?;
            file.write.lock().await.base_size = size as u64;
        }
        Ok(())
    }
}

impl ToolFilesystem for Files {
    fn validate_tool(&self, ino: u64, fh: u64) -> Result<(), FsError> {
        let file = self.handle(ino, fh).map_err(|_| FsError::BadHandle)?;
        if !file.executable {
            return Err(FsError::NotTool);
        }
        Ok(())
    }

    fn release(&self, ino: u64, fh: u64) -> bool {
        let mut handles = self.handles.lock().unwrap();
        if handles.get(&fh).is_none_or(|file| file.ino != ino) {
            return false;
        }
        handles.remove(&fh);
        true
    }

    fn clear_handles(&self) {
        self.handles.lock().unwrap().clear();
    }

    async fn invoke(
        &self,
        ino: u64,
        fh: u64,
        arguments: Map<String, Value>,
    ) -> Result<ToolOutput, FsError> {
        self.validate_tool(ino, fh)?;
        let file = self.handle(ino, fh).map_err(|_| FsError::BadHandle)?;
        let metadata = self.namespace.stat(&file.path).await.map_err(fs_error)?;
        // Recheck after open: chmod/reconfiguration must revoke pending calls.
        if metadata.kind != FileKind::File || metadata.mode & 0o100 == 0 {
            return Err(FsError::PermissionDenied);
        }
        let result = self
            .namespace
            .execute(&file.path, arguments)
            .await
            .map_err(fs_error)?;
        let (value, status) = if result["isError"] == true {
            (result, ToolStatus::Error)
        } else if let Some(value) = result.get("structuredContent") {
            (value.clone(), ToolStatus::Json)
        } else if let Some(content) = result["content"].as_array()
            && let [text] = content.as_slice()
            && text["type"] == "text"
            && text.get("annotations").is_none()
        {
            (text["text"].clone(), ToolStatus::Text)
        } else {
            (result["content"].clone(), ToolStatus::Json)
        };
        Ok(ToolOutput {
            bytes: serde_json::to_vec(&value).map_err(|_| FsError::Io)?,
            status,
        })
    }
}

fn fs_error(error: i32) -> FsError {
    match error {
        libc::EACCES | libc::EPERM | libc::EROFS => FsError::PermissionDenied,
        libc::ENOENT => FsError::NotFound,
        libc::EBADF => FsError::BadHandle,
        libc::EISDIR => FsError::IsDirectory,
        _ => FsError::Io,
    }
}

fn parent_path(path: &str) -> &str {
    path.rsplit_once('/')
        .map(|(parent, _)| if parent.is_empty() { "/" } else { parent })
        .unwrap_or("/")
}

fn slice(bytes: &[u8], offset: u64, size: usize) -> Vec<u8> {
    let offset = usize::try_from(offset)
        .unwrap_or(usize::MAX)
        .min(bytes.len());
    bytes[offset..offset.saturating_add(size).min(bytes.len())].to_vec()
}

fn write_bytes(bytes: &mut Vec<u8>, offset: usize, data: &[u8]) -> Result<(), i32> {
    let end = offset
        .checked_add(data.len())
        .filter(|end| *end <= MAX_WRITE)
        .ok_or(libc::EFBIG)?;
    if bytes.len() < end {
        bytes.resize(end, 0);
    }
    bytes[offset..end].copy_from_slice(data);
    Ok(())
}

fn xattrs(metadata: &Metadata) -> Vec<(&'static str, Vec<u8>)> {
    let Some(descriptor) = &metadata.descriptor else {
        return Vec::new();
    };
    let mut attrs = vec![
        (
            "user.mcp.name",
            descriptor["name"]
                .as_str()
                .unwrap_or("")
                .as_bytes()
                .to_vec(),
        ),
        ("user.mcp.mime_type", b"text/x-shellscript".to_vec()),
        (
            "user.mcp.input_schema",
            serde_json::to_vec(&descriptor["inputSchema"]).unwrap(),
        ),
    ];
    if let Some(schema) = descriptor.get("outputSchema") {
        attrs.push((
            "user.mcp.output_schema",
            serde_json::to_vec(schema).unwrap(),
        ));
    }
    if let Some(description) = descriptor["description"].as_str() {
        attrs.push(("user.mcp.description", description.as_bytes().to_vec()));
    }
    attrs
}

fn xattr(reply: ReplyXattr, size: u32, bytes: &[u8]) {
    if bytes.len() > 65_536 {
        reply.error(libc::E2BIG);
    } else if size == 0 {
        reply.size(bytes.len() as u32);
    } else if (size as usize) < bytes.len() {
        reply.error(libc::ERANGE);
    } else {
        reply.data(bytes);
    }
}

impl Filesystem for Mount {
    fn init(&mut self, _: &Request<'_>, config: &mut fuser::KernelConfig) -> Result<(), i32> {
        // O_TRUNC must reach open before its replacement buffer is created.
        // A separate setattr after open would truncate the source but leave
        // the old buffered tail available to reappear on the next flush.
        config
            .add_capabilities(fuser::consts::FUSE_ATOMIC_O_TRUNC)
            .map_err(|_| libc::ENOTSUP)
    }

    fn lookup(&mut self, _: &Request<'_>, parent: u64, name: &OsStr, reply: ReplyEntry) {
        let path = match self.files.child(parent, name) {
            Ok(path) => path,
            Err(error) => return reply.error(error),
        };
        let files = self.files.clone();
        self.runtime.spawn(async move {
            let result = async {
                let metadata = files.namespace.stat(&path).await?;
                let ino = files.inode(&path)?;
                let size = files
                    .namespace
                    .script(&metadata)
                    .map_or(metadata.size, |script| script.len() as u64);
                Ok::<_, i32>(files.file_attr(ino, &metadata, size))
            }
            .await;
            match result {
                Ok(attr) => reply.entry(&TTL, &attr, 0),
                Err(error) => reply.error(error),
            }
        });
    }

    fn getattr(&mut self, _: &Request<'_>, ino: u64, fh: Option<u64>, reply: ReplyAttr) {
        let files = self.files.clone();
        self.runtime.spawn(async move {
            match files.attr(ino, fh).await {
                Ok(attr) => reply.attr(&TTL, &attr),
                Err(error) => reply.error(error),
            }
        });
    }

    fn readdir(
        &mut self,
        _: &Request<'_>,
        ino: u64,
        _: u64,
        offset: i64,
        mut reply: ReplyDirectory,
    ) {
        let Ok(offset) = usize::try_from(offset) else {
            return reply.error(libc::EINVAL);
        };
        let files = self.files.clone();
        self.runtime.spawn(async move {
            let result = async {
                let path = files.path(ino)?;
                let metadata = files.namespace.list(&path).await?;
                let parent = files.inode(parent_path(&path))?;
                let mut entries = vec![
                    (".".to_owned(), ino, FileType::Directory),
                    ("..".to_owned(), parent, FileType::Directory),
                ];
                for metadata in metadata {
                    let ino = files.inode(&metadata.path)?;
                    let name = metadata
                        .path
                        .rsplit('/')
                        .next()
                        .ok_or(libc::EIO)?
                        .to_owned();
                    entries.push((name, ino, file_type(metadata.kind)));
                }
                Ok::<_, i32>(entries)
            }
            .await;
            match result {
                Ok(entries) => {
                    for (index, (name, ino, kind)) in entries.into_iter().enumerate().skip(offset) {
                        if reply.add(ino, (index + 1) as i64, kind, name) {
                            break;
                        }
                    }
                    reply.ok();
                }
                Err(error) => reply.error(error),
            }
        });
    }

    fn open(&mut self, _: &Request<'_>, ino: u64, flags: i32, reply: ReplyOpen) {
        let files = self.files.clone();
        self.runtime.spawn(async move {
            match files.open(ino, flags).await {
                Ok(fh) => reply.opened(fh, files.open_flags(ino, fh)),
                Err(error) => reply.error(error),
            }
        });
    }

    fn read(
        &mut self,
        _: &Request<'_>,
        ino: u64,
        fh: u64,
        offset: i64,
        size: u32,
        _: i32,
        _: Option<u64>,
        reply: ReplyData,
    ) {
        let Ok(offset) = u64::try_from(offset) else {
            return reply.error(libc::EINVAL);
        };
        let files = self.files.clone();
        self.runtime.spawn(async move {
            match files.read(ino, fh, offset, size as usize).await {
                Ok(bytes) => reply.data(&bytes),
                Err(error) => reply.error(error),
            }
        });
    }

    fn write(
        &mut self,
        _: &Request<'_>,
        ino: u64,
        fh: u64,
        offset: i64,
        data: &[u8],
        _: u32,
        _: i32,
        _: Option<u64>,
        reply: ReplyWrite,
    ) {
        let Ok(offset) = u64::try_from(offset) else {
            return reply.error(libc::EINVAL);
        };
        let data = data.to_vec();
        let files = self.files.clone();
        self.runtime.spawn(async move {
            match files.write(ino, fh, offset, &data).await {
                Ok(()) => reply.written(data.len() as u32),
                Err(error) => reply.error(error),
            }
        });
    }

    fn flush(&mut self, _: &Request<'_>, ino: u64, fh: u64, _: u64, reply: ReplyEmpty) {
        let files = self.files.clone();
        self.runtime.spawn(async move {
            match files.flush(ino, fh).await {
                Ok(()) => reply.ok(),
                Err(error) => reply.error(error),
            }
        });
    }

    fn fsync(&mut self, _: &Request<'_>, ino: u64, fh: u64, _: bool, reply: ReplyEmpty) {
        let files = self.files.clone();
        self.runtime.spawn(async move {
            match files.flush(ino, fh).await {
                Ok(()) => reply.ok(),
                Err(error) => reply.error(error),
            }
        });
    }

    fn release(
        &mut self,
        _: &Request<'_>,
        ino: u64,
        fh: u64,
        _: i32,
        _: Option<u64>,
        _: bool,
        reply: ReplyEmpty,
    ) {
        let files = self.files.clone();
        let ioctls = self.ioctls.clone();
        self.runtime.spawn(async move {
            let result = files.flush(ino, fh).await;
            ioctls.release(files.as_ref(), ino, fh);
            match result {
                Ok(()) => reply.ok(),
                Err(error) => reply.error(error),
            }
        });
    }

    fn create(
        &mut self,
        _: &Request<'_>,
        parent: u64,
        name: &OsStr,
        mode: u32,
        umask: u32,
        flags: i32,
        reply: ReplyCreate,
    ) {
        let path = match name
            .to_str()
            .ok_or(libc::EINVAL)
            .and_then(|name| child_path(&self.files.path(parent)?, name))
        {
            Ok(path) => path,
            Err(error) => return reply.error(error),
        };
        let files = self.files.clone();
        self.runtime.spawn(async move {
            let result = async {
                // Creation itself is exclusive and atomic. Mode is sent to the
                // shared operation layer; older backends may use their umask.
                let created = files.namespace.operation("create", serde_json::json!({
                    "path": path, "base64": "", "mode": format!("{:04o}", mode & !umask & 0o7777),
                })).await;
                match created {
                    Ok(_) => {}
                    Err(libc::EEXIST) if flags & libc::O_EXCL == 0 => {}
                    Err(error) => return Err(error),
                }
                let ino = files.inode(&path)?;
                let fh = files.open(ino, flags).await?;
                match files.attr(ino, Some(fh)).await {
                    Ok(attr) => Ok((attr, fh)),
                    Err(error) => {
                        files.release(ino, fh);
                        Err(error)
                    }
                }
            }
            .await;
            match result {
                Ok((attr, fh)) => reply.created(&TTL, &attr, 0, fh, files.open_flags(attr.ino, fh)),
                Err(error) => reply.error(error),
            }
        });
    }

    fn setattr(
        &mut self,
        _: &Request<'_>,
        ino: u64,
        mode: Option<u32>,
        uid: Option<u32>,
        gid: Option<u32>,
        size: Option<u64>,
        atime: Option<TimeOrNow>,
        mtime: Option<TimeOrNow>,
        _ctime: Option<SystemTime>,
        fh: Option<u64>,
        crtime: Option<SystemTime>,
        chgtime: Option<SystemTime>,
        bkuptime: Option<SystemTime>,
        flags: Option<u32>,
        reply: ReplyAttr,
    ) {
        if uid.is_some()
            || gid.is_some()
            || atime.is_some()
            || mtime.is_some()
            || crtime.is_some()
            || chgtime.is_some()
            || bkuptime.is_some()
            || flags.is_some()
        {
            return reply.error(libc::ENOTSUP);
        }
        let files = self.files.clone();
        self.runtime.spawn(async move {
            let result = async {
                if let Some(mode) = mode {
                    files.namespace.chmod(&files.path(ino)?, mode).await?;
                }
                if let Some(size) = size {
                    files.truncate(ino, fh, size).await?;
                }
                files.attr(ino, fh).await
            }
            .await;
            match result {
                Ok(attr) => reply.attr(&TTL, &attr),
                Err(error) => reply.error(error),
            }
        });
    }

    fn getxattr(&mut self, _: &Request<'_>, ino: u64, name: &OsStr, size: u32, reply: ReplyXattr) {
        let name = name.to_owned();
        let files = self.files.clone();
        self.runtime.spawn(async move {
            let result = async {
                let metadata = files.namespace.stat(&files.path(ino)?).await?;
                xattrs(&metadata)
                    .into_iter()
                    .find(|(key, _)| OsStr::new(key) == name)
                    .map(|(_, bytes)| bytes)
                    .ok_or(libc::ENODATA)
            }
            .await;
            match result {
                Ok(bytes) => xattr(reply, size, &bytes),
                Err(error) => reply.error(error),
            }
        });
    }

    fn listxattr(&mut self, _: &Request<'_>, ino: u64, size: u32, reply: ReplyXattr) {
        let files = self.files.clone();
        self.runtime.spawn(async move {
            let result = async {
                let metadata = files.namespace.stat(&files.path(ino)?).await?;
                Ok::<Vec<u8>, i32>(
                    xattrs(&metadata)
                        .into_iter()
                        .flat_map(|(name, _)| name.bytes().chain([0]))
                        .collect(),
                )
            }
            .await;
            match result {
                Ok(bytes) => xattr(reply, size, &bytes),
                Err(error) => reply.error(error),
            }
        });
    }

    fn ioctl(
        &mut self,
        _: &Request<'_>,
        ino: u64,
        fh: u64,
        _: u32,
        cmd: u32,
        input: &[u8],
        output: u32,
        reply: ReplyIoctl,
    ) {
        match self
            .ioctls
            .prepare(self.files.as_ref(), ino, fh, cmd, input, output)
        {
            Ok(Prepared::Reply(bytes)) => reply.ioctl(0, &bytes),
            Ok(Prepared::Run(run)) => {
                let files = self.files.clone();
                self.runtime.spawn(async move {
                    match run.execute(files.as_ref()).await {
                        Ok(status) => reply.ioctl(status, &[]),
                        Err(error) => reply.error(error),
                    }
                });
            }
            Err(error) => reply.error(error),
        }
    }

    fn destroy(&mut self) {
        self.ioctls.clear(self.files.as_ref());
    }
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn readonly_fhs_always_bypasses_kernel_read_page_cache() {
        let direct = fuser::consts::FOPEN_DIRECT_IO;
        assert_eq!(open_data_flags(true, true), direct);
        assert_eq!(open_data_flags(true, false), direct);
        assert_eq!(open_data_flags(false, false), direct);
        // Existing native/legacy known-size read-open policy is unchanged.
        assert_eq!(open_data_flags(false, true), 0);
    }

    #[test]
    fn oversized_or_overflowing_writes_leave_the_buffer_unchanged() {
        let mut bytes = b"original".to_vec();
        assert_eq!(write_bytes(&mut bytes, MAX_WRITE, b"x"), Err(libc::EFBIG));
        assert_eq!(write_bytes(&mut bytes, usize::MAX, b"x"), Err(libc::EFBIG));
        assert_eq!(bytes, b"original");
        write_bytes(&mut bytes, 10, b"x").unwrap();
        assert_eq!(bytes, b"original\0\0x");
    }

    #[test]
    fn path_inodes_keep_the_original_directory_structure() {
        assert_eq!(parent_path("/team/notes/search"), "/team/notes");
        assert_eq!(parent_path("/team"), "/");
        assert_eq!(parent_path("/"), "/");
    }

    #[tokio::test]
    async fn uncertain_append_is_not_replayed_by_fsync_or_close() {
        let appends = Arc::new(AtomicUsize::new(0));
        let called = appends.clone();
        let namespace = Arc::new(Namespace {
            source: Source::Test(Arc::new(move |command| {
                if command.starts_with("stat ") {
                    return Ok(
                        serde_json::json!({"structuredContent":{"path":"/note","kind":"file","mode":"0600","size":4}}),
                    );
                }
                assert!(command.starts_with("append "));
                called.fetch_add(1, Ordering::SeqCst);
                // Model a transport failure after the server committed bytes.
                Err(libc::EIO)
            })),
            helper: "/ssmcp".into(),
            mounted: SystemTime::UNIX_EPOCH,
        });
        let mount = Mount::new(namespace, Handle::current());
        let ino = mount.files.inode("/note").unwrap();
        let fh = mount
            .files
            .open(ino, libc::O_WRONLY | libc::O_APPEND)
            .await
            .unwrap();
        mount.files.write(ino, fh, 4, b" once").await.unwrap();
        assert_eq!(mount.files.flush(ino, fh).await, Err(libc::EIO));
        assert_eq!(mount.files.flush(ino, fh).await, Err(libc::EIO));
        assert_eq!(mount.files.flush(ino, fh).await, Err(libc::EIO));
        assert_eq!(appends.load(Ordering::SeqCst), 1);
        mount.ioctls.release(mount.files.as_ref(), ino, fh);
    }

    #[tokio::test]
    async fn repeated_flush_does_not_append_the_same_bytes_twice() {
        let appends = Arc::new(AtomicUsize::new(0));
        let called = appends.clone();
        let namespace = Arc::new(Namespace {
            source: Source::Test(Arc::new(move |command| {
                if command.starts_with("stat ") {
                    return Ok(
                        serde_json::json!({"structuredContent":{"path":"/note","kind":"file","mode":"0600","size":0}}),
                    );
                }
                assert!(command.starts_with("append "));
                called.fetch_add(1, Ordering::SeqCst);
                Ok(serde_json::json!({"structuredContent":{}}))
            })),
            helper: "/ssmcp".into(),
            mounted: SystemTime::UNIX_EPOCH,
        });
        let mount = Mount::new(namespace, Handle::current());
        let ino = mount.files.inode("/note").unwrap();
        let fh = mount
            .files
            .open(ino, libc::O_WRONLY | libc::O_APPEND)
            .await
            .unwrap();
        mount.files.write(ino, fh, 0, b"a").await.unwrap();
        mount.files.flush(ino, fh).await.unwrap();
        mount.files.flush(ino, fh).await.unwrap();
        assert_eq!(appends.load(Ordering::SeqCst), 1);
        mount.files.write(ino, fh, 1, b"b").await.unwrap();
        mount.files.flush(ino, fh).await.unwrap();
        mount.files.flush(ino, fh).await.unwrap();
        assert_eq!(appends.load(Ordering::SeqCst), 2);
    }
}
