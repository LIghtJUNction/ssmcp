//! Capability-scoped access to one configured file or directory.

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

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt as _};
use cap_std::{
    ambient_authority,
    fs::{Dir, File, Metadata, OpenOptions},
};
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Info {
    pub(crate) kind: &'static str,
    modified_at: Option<u64>,
    permissions: String,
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
        #[cfg(unix)]
        let permissions = {
            use cap_std::fs::PermissionsExt as _;
            format!("{:04o}", meta.permissions().mode() & 0o7777)
        };
        #[cfg(not(unix))]
        let permissions = if meta.permissions().readonly() {
            "read-only"
        } else {
            "read-write"
        }
        .into();
        Ok(Self {
            kind,
            modified_at: meta
                .modified()
                .ok()
                .and_then(|time| time.into_std().duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs()),
            permissions,
            size: meta.is_file().then(|| meta.len()),
        })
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

impl NativeMount {
    pub(crate) fn open(path: &Path, directory: bool, read_only: bool) -> Result<Self> {
        let (root, file) = if directory {
            let path = path.canonicalize()?;
            (Dir::open_ambient_dir(path, ambient_authority())?, None)
        } else {
            let parent = path.parent().ok_or("file mount needs a parent directory")?;
            let name = path.file_name().ok_or("file mount needs a filename")?;
            (
                Dir::open_ambient_dir(parent, ambient_authority())?,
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

    pub(crate) fn read_only(&self) -> bool {
        self.read_only
    }

    pub(crate) fn is_directory(&self) -> bool {
        self.file.is_none()
    }

    fn directory(&self, path: &str) -> io::Result<Dir> {
        if !self.is_directory() {
            return Err(io::Error::other("directory not found"));
        }
        let mut dir = self.root.try_clone()?;
        if !path.is_empty() {
            for part in path.split('/') {
                if !valid_segment(part) {
                    return Err(io::Error::other("invalid file path"));
                }
                dir = dir.open_dir_nofollow(part)?;
            }
        }
        Ok(dir)
    }

    fn file_location<'a>(&'a self, path: &'a str) -> io::Result<(Dir, &'a Path)> {
        if let Some(name) = &self.file {
            if path.is_empty() {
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
        Info::from_metadata(meta)
    }

    pub(crate) fn entries(&self, path: &str) -> io::Result<Vec<(String, Info)>> {
        let dir = self.directory(path)?;
        let mut entries = Vec::new();
        for entry in dir.entries()? {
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
                entries.push((name, info));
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

    pub(crate) fn write(&self, path: &str, action: WriteAction<'_>) -> Result<()> {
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
            }
            temp.sync_all()?;
            drop(temp);
            if create {
                match dir.hard_link(&temp_name, &dir, name) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(error),
                    // Some filesystems, including Android shared storage, reject hard links.
                    Err(_) => create_exclusive(&dir, name, bytes),
                }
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

fn create_exclusive(dir: &Dir, name: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = new_file(dir, name)?;
    let status = file.write_all(bytes).and_then(|()| file.sync_all());
    if status.is_err() {
        drop(file);
        let _ = dir.remove_file(name);
    }
    status
}

enum Access {
    Read,
    Write,
    Update,
    Append,
}

fn open_regular(dir: &Dir, name: &Path, access: Access) -> io::Result<File> {
    let error = || io::Error::other("expected a regular file");
    if !dir.symlink_metadata(name)?.is_file() {
        return Err(error());
    }
    let mut options = OpenOptions::new();
    match access {
        Access::Read => options.read(true),
        Access::Write => options.write(true),
        Access::Update => options.read(true).write(true),
        Access::Append => options.append(true),
    };
    options.follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = dir.open_with(name, &options)?;
    if !file.metadata()?.is_file() {
        return Err(error());
    }
    Ok(file)
}
