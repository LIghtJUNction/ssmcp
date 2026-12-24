//! Private local state directory and credential file permission helpers for publisher OAuth.
use crate::Result;
use std::{
    env,
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

#[cfg(unix)]
use super::device_identity;

pub(super) fn state_root(explicit: Option<PathBuf>) -> Result<PathBuf> {
    let dir = explicit
        .or_else(|| {
            env::var_os("XDG_STATE_HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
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
        .ok_or("cannot determine the SSMCP state directory")?;
    Ok(dir.join("ssmcp"))
}

/// Resolve the name used by a locally publishing device for route references.
#[cfg(unix)]
pub(crate) fn resolve_publisher_name(configured: Option<&str>) -> Result<Option<String>> {
    if configured != Some(crate::config::HOSTNAME_PUBLISHER) {
        return Ok(configured.map(str::to_owned));
    }
    device_identity::resolve(configured, &state_root(None)?.join("oauth"))
}

pub(super) fn state_directory(explicit: Option<PathBuf>, oauth: bool) -> Result<PathBuf> {
    let parent = state_root(explicit)?;
    fs::create_dir_all(&parent)?;
    let directory = parent.join("oauth");
    if !oauth {
        return Ok(directory);
    }
    prepare_private_directory(&directory)?;
    Ok(directory)
}

pub(super) fn prepare_private_directory(directory: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(directory) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(directory)?;
    if !metadata.is_dir() || !private(&metadata) {
        return Err("OAuth credential directory must be private and owned by you".into());
    }
    Ok(())
}

pub(super) fn private(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid requires no arguments.
        metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

pub(super) fn open_private(path: &Path, lock: bool) -> io::Result<File> {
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
    if !metadata.is_file() || !private(&metadata) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "OAuth credential file must be private and owned by you",
        ));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_root_rejects_relative_explicit_path_and_accepts_absolute() {
        assert!(state_root(Some(PathBuf::from("relative/state"))).is_err());
        let abs = PathBuf::from(if cfg!(windows) {
            r"C:\ssmcp-state"
        } else {
            "/tmp/ssmcp-state"
        });
        assert_eq!(state_root(Some(abs.clone())).unwrap(), abs.join("ssmcp"));
    }
}
