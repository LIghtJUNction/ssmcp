//! Capability-scoped access to one configured file or directory.

mod execute;
pub(crate) mod transfer;

#[cfg(test)]
pub(crate) mod tests;

use std::{
    ffi::OsString,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path},
    sync::Mutex,
    time::UNIX_EPOCH,
};

use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt as _};
use cap_std::fs::{Dir, File, Metadata, OpenOptions};
use serde::Serialize;

use crate::Result;

pub(crate) const FILE_LIMIT: usize = 256 * 1024;
const ENTRY_LIMIT: usize = 4096;
const TEMP_PREFIX: &str = ".ssmcp-edit-";

pub(crate) struct NativeMount {
    root: Dir,
    file: Option<OsString>,
    read_only: bool,
    writes: Mutex<()>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Info {
    pub(crate) kind: &'static str,
    modified_at: Option<u64>,
    pub(crate) mode: String,
    size: Option<u64>,
}

impl Info {
    fn from_metadata(meta: Metadata) -> io::Result<Self> {
        let kind = if meta.is_dir() {
            "directory"
        } else if meta.is_file() {
            "file"
        } else {
            return Err(io::Error::other("not a regular file or directory"));
        };
        let effective = effective_permissions(&meta)?;
        #[cfg(unix)]
        let raw = {
            use cap_std::fs::PermissionsExt as _;
            (meta.permissions().mode() & 0o777) as u16
        };
        #[cfg(not(unix))]
        let raw = effective * 0o111;
        // Host UID/GID classes are not receiver identities. The owner column
        // describes what the publishing process can actually do; all other
        // columns are capped by that same capability.
        let mut mode = ((raw & 0o077) | (effective << 6)) & (effective * 0o111);
        if kind == "file" && !cfg!(any(target_os = "linux", target_os = "android")) {
            mode &= !0o111;
        }
        Ok(Self {
            kind,
            modified_at: meta
                .modified()
                .ok()
                .and_then(|time| time.into_std().duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs()),
            mode: format!("{mode:04o}"),
            size: meta.is_file().then(|| meta.len()),
        })
    }

    pub(crate) fn mode(&self) -> u16 {
        u16::from_str_radix(&self.mode, 8).expect("generated mode")
    }

    fn restrict(mut self, read_only: bool) -> Self {
        if read_only {
            let cap = if self.kind == "directory" {
                0o555
            } else {
                0o444
            };
            self.mode = format!("{:04o}", self.mode() & cap);
        }
        self
    }
}

/// Match the publisher's real effective UID, GID and supplementary groups.
/// Do not use root's DAC override to bypass explicitly missing exported bits.
fn effective_permissions(meta: &Metadata) -> io::Result<u16> {
    #[cfg(unix)]
    {
        use cap_std::fs::{MetadataExt as _, PermissionsExt as _};
        let mode = meta.permissions().mode() as u16;
        // SAFETY: the identity getters have no preconditions.
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        let shift = if uid == meta.uid() {
            6
        } else if gid == meta.gid() {
            3
        } else {
            // SAFETY: a zero-sized query requires no writable group array.
            let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
            if count < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut groups = vec![0 as libc::gid_t; count as usize];
            // SAFETY: groups has capacity for exactly count group IDs.
            let actual = unsafe { libc::getgroups(count, groups.as_mut_ptr()) };
            if actual < 0 {
                return Err(io::Error::last_os_error());
            }
            groups.truncate(actual as usize);
            if groups.contains(&meta.gid()) { 3 } else { 0 }
        };
        Ok((mode >> shift) & 0o7)
    }
    #[cfg(not(unix))]
    {
        Ok((if meta.permissions().readonly() {
            0o4
        } else {
            0o6
        }) | if meta.is_dir() { 0o1 } else { 0 })
    }
}

fn require_permissions(meta: &Metadata, required: u16) -> io::Result<()> {
    if effective_permissions(meta)? & required == required {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "permission denied",
        ))
    }
}

pub(crate) fn valid_segment(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(TEMP_PREFIX)
        && !name
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '/' | '\\' | ':'))
        && matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
}

// Darwin's ordinary directory open requires read permission. A search handle
// preserves Unix x-only traversal without granting directory listing rights.
fn open_mount_dir(path: &Path) -> io::Result<Dir> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_SEARCH | libc::O_CLOEXEC)
            .open(path)?;
        Ok(Dir::from_std_file(file))
    }
    #[cfg(not(target_os = "macos"))]
    Dir::open_ambient_dir(path, cap_std::ambient_authority())
}

fn open_child_dir(dir: &Dir, name: &str) -> io::Result<Dir> {
    #[cfg(target_os = "macos")]
    {
        use cap_std::fs::OpenOptionsExt as _;
        let mut options = OpenOptions::new();
        options
            .read(true)
            .custom_flags(libc::O_SEARCH)
            .follow(FollowSymlinks::No);
        Ok(Dir::from_std_file(dir.open_with(name, &options)?.into_std()))
    }
    #[cfg(not(target_os = "macos"))]
    {
        use cap_fs_ext::DirExt as _;
        dir.open_dir_nofollow(name)
    }
}

impl NativeMount {
    /// The owner explicitly selected this source. Resolve that source once;
    /// accesses inside the resulting capability never follow symlinks.
    pub(crate) fn open_auto(path: &Path) -> Result<Self> {
        let path = path.canonicalize()?;
        let metadata = std::fs::metadata(&path)?;
        if !metadata.is_dir() && !metadata.is_file() {
            return Err("source is not a regular file or directory".into());
        }
        Self::open(&path, metadata.is_dir(), false)
    }

    pub(crate) fn open(path: &Path, directory: bool, read_only: bool) -> Result<Self> {
        let (root, file) = if directory {
            let path = path.canonicalize()?;
            (open_mount_dir(&path)?, None)
        } else {
            let parent = path.parent().ok_or("file mount needs a parent directory")?;
            let name = path.file_name().ok_or("file mount needs a filename")?;
            (
                open_mount_dir(parent)?,
                Some(name.to_owned()),
            )
        };
        let mount = Self {
            root,
            file,
            read_only,
            writes: Mutex::new(()),
        };
        mount.info("")?;
        Ok(mount)
    }

    pub(crate) fn is_directory(&self) -> bool {
        self.file.is_none()
    }

    fn directory(&self, path: &str) -> io::Result<Dir> {
        if !self.is_directory() {
            return Err(io::Error::other("directory not found"));
        }
        let mut dir = self.root.try_clone()?;
        require_permissions(&dir.dir_metadata()?, 0o1)?;
        if !path.is_empty() {
            for part in path.split('/') {
                if !valid_segment(part) {
                    return Err(io::Error::other("invalid file path"));
                }
                dir = open_child_dir(&dir, part)?;
                require_permissions(&dir.dir_metadata()?, 0o1)?;
            }
        }
        Ok(dir)
    }

    fn file_location<'a>(&'a self, path: &'a str) -> io::Result<(Dir, &'a Path)> {
        if let Some(name) = &self.file {
            if path.is_empty() {
                require_permissions(&self.root.dir_metadata()?, 0o1)?;
                return Ok((self.root.try_clone()?, Path::new(name)));
            }
            return Err(io::Error::other("file not found"));
        }
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        if !valid_segment(name) {
            return Err(io::Error::other("expected a file path"));
        }
        Ok((self.directory(parent)?, Path::new(name)))
    }

    pub(crate) fn info(&self, path: &str) -> io::Result<Info> {
        let meta = if path.is_empty() && self.is_directory() {
            self.root.dir_metadata()?
        } else {
            let (dir, name) = self.file_location(path)?;
            let meta = dir.symlink_metadata(name)?;
            if !self.is_directory() && !meta.is_file() {
                return Err(io::Error::other("expected a regular file"));
            }
            meta
        };
        Info::from_metadata(meta).map(|info| info.restrict(self.read_only))
    }

    pub(crate) fn entries(&self, path: &str) -> io::Result<Vec<(String, Info)>> {
        let dir = self.directory(path)?;
        require_permissions(&dir.dir_metadata()?, 0o5)?;
        let mut entries = Vec::new();
        // Reopen a readable descriptor for enumeration on Darwin; O_SEARCH
        // is intentionally insufficient for reading directory entries.
        #[cfg(target_os = "macos")]
        let iterator = dir.read_dir(".")?;
        #[cfg(not(target_os = "macos"))]
        let iterator = dir.entries()?;
        for entry in iterator {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !valid_segment(&name) {
                continue;
            }
            // Query without following links. An entry may also disappear while a directory is listed.
            let meta = match dir.symlink_metadata(&name) {
                Ok(meta) => meta,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if let Ok(info) = Info::from_metadata(meta) {
                if entries.len() >= ENTRY_LIMIT {
                    return Err(io::Error::other("directory has more than 4096 entries"));
                }
                entries.push((name, info.restrict(self.read_only)));
            }
        }
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok(entries)
    }

    pub(crate) fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let (dir, name) = self.file_location(path)?;
        read_bounded(open_regular(&dir, name, Access::Read)?)
    }

    pub(crate) fn read_range(
        &self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> io::Result<ReadChunk> {
        let (dir, name) = self.file_location(path)?;
        let file = open_regular(&dir, name, Access::Read)?;
        let size = file.metadata()?.len();
        read_range(file, size, offset, limit)
    }

    pub(crate) fn append(&self, path: &str, bytes: &[u8]) -> Result<(usize, u64)> {
        if self.read_only {
            return Err("mount is read-only".into());
        }
        if bytes.len() > FILE_LIMIT {
            return Err("append exceeds 256 KiB".into());
        }
        let _guard = self
            .writes
            .lock()
            .map_err(|_| "file writer is unavailable")?;
        let (dir, name) = self.file_location(path)?;
        let mut file = open_regular(&dir, name, Access::Append)?;
        // One OS append operation keeps successful records together, including
        // writers using another mount of the same file. Never seek to its size.
        let written = loop {
            match file.write(bytes) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => {
                    break result.map_err(|error| {
                        io::Error::other(format!("append failed: {error}; inspect before retrying"))
                    })?;
                }
            }
        };
        if written != bytes.len() {
            return Err(format!(
                "append wrote {written} of {} bytes; inspect the file before retrying",
                bytes.len()
            )
            .into());
        }
        file.sync_all().map_err(|error| {
            io::Error::other(format!(
                "append wrote {written} bytes but sync failed: {error}; inspect before retrying"
            ))
        })?;
        // Other appenders may already have advanced the observed size.
        let size = file.metadata().map_err(|error| {
            io::Error::other(format!(
                "append wrote {written} bytes but metadata failed: {error}; inspect before retrying"
            ))
        })?.len();
        Ok((written, size))
    }

    pub(crate) fn create_with_mode(
        &self,
        path: &str,
        bytes: &[u8],
        mode: Option<u16>,
    ) -> Result<()> {
        self.write_inner(path, WriteAction::Create(bytes), mode)
    }

    pub(crate) fn write(&self, path: &str, action: WriteAction<'_>) -> Result<()> {
        self.write_inner(path, action, None)
    }

    fn write_inner(&self, path: &str, action: WriteAction<'_>, mode: Option<u16>) -> Result<()> {
        if mode.is_some_and(|mode| mode > 0o777) {
            return Err("mode must contain only rwx permission bits (0000..0777)".into());
        }
        #[cfg(not(unix))]
        if mode.is_some() {
            return Err("setting file mode requires a Unix filesystem".into());
        }
        if self.read_only {
            return Err("mount is read-only".into());
        }
        let create = matches!(action, WriteAction::Create(_));
        if create && !self.is_directory() {
            return Err("create requires a directory mount".into());
        }
        let _guard = self
            .writes
            .lock()
            .map_err(|_| "file writer is unavailable")?;
        let (dir, name) = self.file_location(path)?;
        require_permissions(&dir.dir_metadata()?, 0o3)?;
        let original = if create {
            None
        } else {
            let access = if matches!(action, WriteAction::Edit { .. }) {
                Access::Update
            } else {
                Access::Write
            };
            let file = open_regular(&dir, name, access)?;
            let permissions = file.metadata()?.permissions();
            Some((file, permissions))
        };
        let edited;
        let bytes = match action {
            WriteAction::Create(bytes) | WriteAction::Replace(bytes) => bytes,
            WriteAction::Edit { old, new } => {
                let (file, _) = original.as_ref().ok_or("edit requires an existing file")?;
                edited = edit_text(read_bounded(file)?, old, new)?;
                edited.as_bytes()
            }
        };
        if bytes.len() > FILE_LIMIT {
            return Err("file exceeds 256 KiB".into());
        }
        let random = ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new())
            .map_err(|_| "could not generate a temporary filename")?;
        let temp_name = format!(
            "{TEMP_PREFIX}{}",
            data_encoding::HEXLOWER.encode(&random.expose())
        );
        let mut temp = new_file(&dir, Path::new(&temp_name))?;
        let result = (|| -> io::Result<()> {
            temp.write_all(bytes)?;
            if let Some((_, permissions)) = original {
                #[cfg(unix)]
                let permissions = {
                    use cap_std::fs::PermissionsExt as _;
                    cap_std::fs::Permissions::from_mode(permissions.mode() & 0o777)
                };
                temp.set_permissions(permissions)?;
            } else if let Some(mode) = mode {
                #[cfg(unix)]
                {
                    use cap_std::fs::PermissionsExt as _;
                    temp.set_permissions(cap_std::fs::Permissions::from_mode(mode as u32))?;
                }
                #[cfg(not(unix))]
                let _ = mode;
            }
            temp.sync_all()?;
            drop(temp);
            if create {
                transfer::rename_new(&dir, &temp_name, name)
            } else {
                dir.rename(&temp_name, &dir, name)
            }
        })();
        let _ = dir.remove_file(&temp_name);
        result?;
        Ok(())
    }
}

pub(crate) enum WriteAction<'a> {
    Create(&'a [u8]),
    Replace(&'a [u8]),
    Edit { old: &'a str, new: &'a str },
}

pub(crate) struct ReadChunk {
    pub(crate) bytes: Vec<u8>,
    pub(crate) offset: u64,
    pub(crate) size: u64,
}

pub(crate) fn read_range(
    mut file: impl Read + Seek,
    size: u64,
    offset: u64,
    limit: usize,
) -> io::Result<ReadChunk> {
    if !(1..=FILE_LIMIT).contains(&limit) {
        return Err(io::Error::other("limit must be between 1 and 262144 bytes"));
    }
    if offset > size {
        return Err(io::Error::other(
            "offset exceeds current file size; the file may have been truncated",
        ));
    }
    file.seek(SeekFrom::Start(offset))?;
    let count = (size - offset).min(limit as u64);
    let mut bytes = Vec::with_capacity(count as usize);
    file.take(count).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != count {
        return Err(io::Error::other(
            "file changed during read; inspect before continuing",
        ));
    }
    Ok(ReadChunk {
        bytes,
        offset,
        size,
    })
}

fn read_bounded(file: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take((FILE_LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > FILE_LIMIT {
        return Err(io::Error::other("file exceeds 256 KiB"));
    }
    Ok(bytes)
}

fn edit_text(bytes: Vec<u8>, old: &str, new: &str) -> Result<String> {
    if old.is_empty() {
        return Err("edit requires nonempty old_text".into());
    }
    let mut text = String::from_utf8(bytes).map_err(|_| "edit requires a UTF-8 text file")?;
    let start = text.find(old).ok_or("old_text was not found")?;
    let end = start + old.len();
    let next_char = text[start..].chars().next().expect("matched nonempty text");
    if text[start + next_char.len_utf8()..].contains(old) {
        return Err("old_text matches more than once; include surrounding text".into());
    }
    if text.len() - old.len() + new.len() > FILE_LIMIT {
        return Err("file exceeds 256 KiB".into());
    }
    text.replace_range(start..end, new);
    Ok(text)
}

fn new_file(dir: &Dir, name: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    dir.open_with(name, &options)
}

enum Access {
    Read,
    Write,
    Update,
    Append,
    #[cfg(any(target_os = "linux", target_os = "android"))]
    Execute,
}

fn open_regular(dir: &Dir, name: &Path, access: Access) -> io::Result<File> {
    let error = || io::Error::other("expected a regular file");
    let metadata = dir.symlink_metadata(name)?;
    if !metadata.is_file() {
        return Err(error());
    }
    let required = match access {
        Access::Read => 0o4,
        Access::Write | Access::Append => 0o2,
        Access::Update => 0o6,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        Access::Execute => 0o1,
    };
    require_permissions(&metadata, required)?;
    let mut options = OpenOptions::new();
    match access {
        Access::Read => options.read(true),
        Access::Write => options.write(true),
        Access::Update => options.read(true).write(true),
        Access::Append => options.append(true),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        Access::Execute => {
            use cap_std::fs::OpenOptionsExt as _;
            // O_PATH pins the executable even when it is execute-only.
            options.read(true).custom_flags(libc::O_PATH)
        }
    };
    options.follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt as _;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if !matches!(access, Access::Execute) {
            options.custom_flags(libc::O_NONBLOCK);
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = dir.open_with(name, &options)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(error());
    }
    require_permissions(&metadata, required)?;
    Ok(file)
}
