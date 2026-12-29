//! Disk-backed transfer staging. Final names are published only after verification.
use super::*;
use std::{
    fs,
    path::PathBuf,
    time::{Duration, SystemTime},
};

#[cfg(windows)]
mod windows;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) size: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    changed: (i64, i64),
    #[cfg(windows)]
    identity: windows::Identity,
}

impl Stamp {
    pub(crate) fn of(file: &fs::File) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;
        let meta = file.metadata()?;
        Ok(Self {
            size: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            device: meta.dev(),
            #[cfg(unix)]
            inode: meta.ino(),
            #[cfg(unix)]
            changed: (meta.ctime(), meta.ctime_nsec()),
            #[cfg(windows)]
            identity: windows::Identity::of(file)?,
        })
    }
}

pub(crate) struct Download {
    pub(crate) size: u64,
    pub(crate) sha256: String,
    pub(crate) stamp: Stamp,
}

pub(crate) struct StagedUpload {
    dir: Dir,
    target: PathBuf,
    temp: String,
    original: Option<Stamp>,
    permissions: Option<fs::Permissions>,
}

impl Drop for StagedUpload {
    fn drop(&mut self) {
        let _ = self.dir.remove_file(&self.temp);
    }
}

/// Default retention duration for temporary staging artifacts in transfer directories.
pub(crate) const DEFAULT_STAGING_TTL_SECS: u64 = 3600;

/// Resolves staging TTL from environment override (`SSMCP_TRANSFER_STAGING_TTL_SECS`),
/// falling back to `DEFAULT_STAGING_TTL_SECS`.
pub(crate) fn staging_ttl_from_env() -> Duration {
    std::env::var("SSMCP_TRANSFER_STAGING_TTL_SECS")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .map(Duration::from_secs)
        .unwrap_or_else(|| Duration::from_secs(DEFAULT_STAGING_TTL_SECS))
}

/// Prunes expired temporary staging files (`.ssmcp-edit-transfer-*`) inside a
/// capability-scoped staging directory without escaping the mount boundary.
pub(crate) fn cleanup_staging_dir_handle(dir: &Dir, max_age: Duration) -> io::Result<usize> {
    use std::time::SystemTime;
    let Ok(entries) = dir.entries() else {
        return Ok(0);
    };
    let cutoff = SystemTime::now()
        .checked_sub(max_age)
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.starts_with(TEMP_PREFIX) {
            continue;
        }
        let Ok(meta) = dir.symlink_metadata(&name) else {
            continue;
        };
        let modified = meta
            .modified()
            .ok()
            .map(cap_std::time::SystemTime::into_std)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if modified <= cutoff {
            let res = if meta.is_dir() {
                dir.remove_dir_all(&name)
            } else {
                dir.remove_file(&name)
            };
            if res.is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
fn cleanup_staging_dir(dir: &Path, max_age: Duration) -> io::Result<usize> {
    let Ok(handle) = Dir::open_ambient_dir(dir, cap_std::ambient_authority()) else {
        return Ok(0);
    };
    cleanup_staging_dir_handle(&handle, max_age)
}

impl NativeMount {
    pub(crate) fn open_download(&self, path: &str, maximum: u64) -> io::Result<(fs::File, Stamp)> {
        let file = self.open_read(path)?.into_std();
        let stamp = Stamp::of(&file)?;
        if stamp.size > maximum {
            return Err(io::Error::other("transfer exceeds 8 GiB"));
        }
        Ok((file, stamp))
    }

    pub(crate) fn prepare_download(&self, path: &str, maximum: u64) -> io::Result<Download> {
        let (mut file, stamp) = self.open_download(path, maximum)?;
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buffer = [0u8; 64 * 1024];
        let mut size = 0u64;
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            size = size
                .checked_add(read as u64)
                .ok_or_else(|| io::Error::other("file is too large"))?;
            if size > maximum {
                return Err(io::Error::other("file grew beyond transfer limit"));
            }
            hash.update(&buffer[..read]);
        }
        if size != stamp.size || Stamp::of(&file)? != stamp {
            return Err(io::Error::other("file changed while preparing download"));
        }
        Ok(Download {
            size,
            sha256: data_encoding::HEXLOWER.encode(hash.finish().as_ref()),
            stamp,
        })
    }

    pub(crate) fn download_reader(&self, path: &str, expected: &Stamp) -> io::Result<fs::File> {
        let file = self.open_read(path)?.into_std();
        if Stamp::of(&file)? != *expected {
            return Err(io::Error::other("file changed; request a new download"));
        }
        Ok(file)
    }

    /// Replace only an existing, readable non-program. Both the preparation
    /// and atomic commit must still refer to the file we inspected.
    pub(crate) fn replace_shared(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > FILE_LIMIT {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let original = Stamp::of(&self.export_reader(path)?)?;
        let (staged, mut writer) = self.prepare_upload(path, true)?;
        if staged.original.as_ref() != Some(&original) {
            return Err(io::Error::other("shared file changed"));
        }
        writer.write_all(bytes)?;
        writer.sync_all()?;
        let stamp = Stamp::of(&writer)?;
        drop(writer);
        self.commit_upload(staged, &stamp)
    }

    pub(crate) fn prepare_upload(
        &self,
        path: &str,
        overwrite: bool,
    ) -> io::Result<(StagedUpload, fs::File)> {
        if self.read_only {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "mount is read-only",
            ));
        }
        if !overwrite && !self.is_directory() {
            return Err(io::Error::other("new files require a directory mount"));
        }
        let _guard = self
            .writes
            .lock()
            .map_err(|_| io::Error::other("file writer is unavailable"))?;
        let (dir, name) = self.file_location(path)?;
        require_permissions(directory_permissions(&dir)?, 0o3)?;
        let (original, permissions) = if overwrite {
            let file = open_regular(&dir, name, Access::Write)?.into_std();
            let metadata = file.metadata()?;
            (Some(Stamp::of(&file)?), Some(metadata.permissions()))
        } else {
            match dir.symlink_metadata(name) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "target already exists; overwrite must be explicit",
                    ));
                }
            }
            (None, None)
        };
        let _ = cleanup_staging_dir_handle(&dir, staging_ttl_from_env());
        let target = name.to_path_buf();
        let random = ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new())
            .map_err(|_| io::Error::other("could not generate temporary filename"))?;
        let temp = format!(
            "{TEMP_PREFIX}transfer-{}",
            data_encoding::HEXLOWER.encode(&random.expose())
        );
        let file = new_file(&dir, Path::new(&temp))?.into_std();
        Ok((
            StagedUpload {
                dir,
                target,
                temp,
                original,
                permissions,
            },
            file,
        ))
    }

    pub(crate) fn commit_upload(&self, staged: StagedUpload, verified: &Stamp) -> io::Result<()> {
        if self.read_only {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "mount is read-only",
            ));
        }
        let _guard = self
            .writes
            .lock()
            .map_err(|_| io::Error::other("file writer is unavailable"))?;
        require_permissions(directory_permissions(&staged.dir)?, 0o3)?;
        let file = open_regular(&staged.dir, Path::new(&staged.temp), Access::Write)?.into_std();
        if Stamp::of(&file)? != *verified {
            return Err(io::Error::other(
                "temporary file changed after verification",
            ));
        }
        if let Some(permissions) = staged.permissions.clone() {
            #[cfg(unix)]
            let permissions = {
                use std::os::unix::fs::PermissionsExt as _;
                fs::Permissions::from_mode(permissions.mode() & 0o777)
            };
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        drop(file);
        if let Some(original) = &staged.original {
            let current = open_regular(&staged.dir, &staged.target, Access::Write)?.into_std();
            if Stamp::of(&current)? != *original {
                return Err(io::Error::other(
                    "target changed during upload; refusing to replace it",
                ));
            }
        }
        if staged.original.is_some() {
            staged.dir.rename(&staged.temp, &staged.dir, &staged.target)
        } else {
            rename_new(&staged.dir, &staged.temp, &staged.target)
        }?;
        drop(_guard);
        #[cfg(any(
            target_os = "android",
            target_os = "linux",
            target_os = "macos",
            windows
        ))]
        media::published(&staged.dir, &staged.target, staged.original.is_none());
        Ok(())
    }
}

pub(super) fn rename_new(dir: &Dir, source: &str, target: &Path) -> io::Result<()> {
    // Linux/Android shared storage may reject hard links; renameat2 keeps both
    // the no-clobber guarantee and atomic visibility without a copy fallback.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::{fd::AsRawFd as _, unix::ffi::OsStrExt as _};
        let source = std::ffi::CString::new(source).map_err(io::Error::other)?;
        let target =
            std::ffi::CString::new(target.as_os_str().as_bytes()).map_err(io::Error::other)?;
        // SAFETY: C strings are NUL-terminated, descriptors stay open for this call.
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                dir.as_raw_fd(),
                source.as_ptr(),
                dir.as_raw_fd(),
                target.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if !matches!(
            error.raw_os_error(),
            Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
        ) {
            return Err(error);
        }
    }
    // Supported on ordinary macOS/Windows filesystems. Never copy to the final
    // filename: a filesystem without either primitive must report failure.
    dir.hard_link(source, dir, target)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::Scratch;
    use super::*;

    #[test]
    fn staging_hides_partial_bytes_and_rejects_target_races() {
        let scratch = Scratch::new();
        let mount = scratch.mount(false);
        let (staged, mut file) = mount.prepare_upload("new", false).unwrap();
        file.write_all(b"complete bytes").unwrap();
        assert!(!scratch.0.join("new").exists());
        assert!(mount.entries("").unwrap().is_empty());
        let verified = Stamp::of(&file).unwrap();
        drop(file);
        fs::write(scratch.0.join("new"), b"other writer").unwrap();
        assert!(mount.commit_upload(staged, &verified).is_err());
        assert_eq!(fs::read(scratch.0.join("new")).unwrap(), b"other writer");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[test]
    fn replacement_checks_original_and_retains_no_partial_files() {
        let scratch = Scratch::new();
        fs::write(scratch.0.join("old"), b"old").unwrap();
        let mount = scratch.mount(false);
        let (staged, mut file) = mount.prepare_upload("old", true).unwrap();
        file.write_all(b"new contents").unwrap();
        let verified = Stamp::of(&file).unwrap();
        drop(file);
        fs::write(scratch.0.join("old"), b"changed while uploading").unwrap();
        assert!(mount.commit_upload(staged, &verified).is_err());
        assert_eq!(
            fs::read(scratch.0.join("old")).unwrap(),
            b"changed while uploading"
        );
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[test]
    fn replaced_temporary_path_cannot_publish_unverified_bytes() {
        let scratch = Scratch::new();
        let mount = scratch.mount(false);
        let (staged, mut file) = mount.prepare_upload("new", false).unwrap();
        file.write_all(b"verified").unwrap();
        let verified = Stamp::of(&file).unwrap();
        let temp = scratch.0.join(&staged.temp);
        fs::remove_file(&temp).unwrap();
        let mut replacement = fs::File::create(&temp).unwrap();
        replacement.write_all(b"tampered").unwrap();
        replacement.sync_all().unwrap();
        replacement
            .set_modified(verified.modified.unwrap())
            .unwrap();
        let metadata = replacement.metadata().unwrap();
        assert_eq!(metadata.len(), verified.size);
        assert_eq!(metadata.modified().ok(), verified.modified);
        drop(replacement);
        drop(file);
        assert!(mount.commit_upload(staged, &verified).is_err());
        assert!(!scratch.0.join("new").exists());
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 0);
    }

    #[test]
    fn replaced_target_with_matching_size_and_time_is_rejected() {
        let scratch = Scratch::new();
        let target = scratch.0.join("old");
        fs::write(&target, b"old").unwrap();
        // Keep the old object alive until the replacement has its own identity.
        let original = fs::File::open(&target).unwrap();
        let modified = original.metadata().unwrap().modified().unwrap();
        let mount = scratch.mount(false);
        let (staged, mut file) = mount.prepare_upload("old", true).unwrap();
        file.write_all(b"new").unwrap();
        let verified = Stamp::of(&file).unwrap();
        fs::remove_file(&target).unwrap();
        let mut replacement = fs::File::create(&target).unwrap();
        replacement.write_all(b"bad").unwrap();
        replacement.sync_all().unwrap();
        replacement.set_modified(modified).unwrap();
        assert_eq!(replacement.metadata().unwrap().len(), 3);
        assert_eq!(
            replacement.metadata().unwrap().modified().unwrap(),
            modified
        );
        drop(replacement);
        drop(original);
        drop(file);
        assert!(mount.commit_upload(staged, &verified).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"bad");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[test]
    fn replaced_download_with_matching_size_and_time_is_rejected() {
        let scratch = Scratch::new();
        let target = scratch.0.join("download");
        fs::write(&target, b"verified").unwrap();
        let original = fs::File::open(&target).unwrap();
        let mount = scratch.mount(false);
        let download = mount.prepare_download("download", 1024).unwrap();
        fs::remove_file(&target).unwrap();
        let mut replacement = fs::File::create(&target).unwrap();
        replacement.write_all(b"tampered").unwrap();
        replacement.sync_all().unwrap();
        replacement
            .set_modified(download.stamp.modified.unwrap())
            .unwrap();
        let metadata = replacement.metadata().unwrap();
        assert_eq!(metadata.len(), download.size);
        assert_eq!(metadata.modified().ok(), download.stamp.modified);
        drop(replacement);
        drop(original);
        assert!(mount.download_reader("download", &download.stamp).is_err());
    }

    #[test]
    fn cleanup_staging_dir_removes_expired_temp_files_only() {
        let scratch = Scratch::new();
        let expired = scratch.0.join(format!("{TEMP_PREFIX}transfer-expired"));
        let keep_file = scratch.0.join("keep.txt");
        fs::write(&expired, b"stale").unwrap();
        fs::write(&keep_file, b"keep").unwrap();
        // Use a zero max_age only after verifying non-matching files are untouched.
        let removed = cleanup_staging_dir(&scratch.0, Duration::from_secs(3600)).unwrap();
        assert_eq!(removed, 0);
        assert!(expired.exists());
        assert!(keep_file.exists());
        assert_eq!(DEFAULT_STAGING_TTL_SECS, 3600);
        assert!(staging_ttl_from_env() >= Duration::from_secs(1));
        let removed_now = cleanup_staging_dir(&scratch.0, Duration::from_secs(0)).unwrap();
        assert_eq!(removed_now, 1);
        assert!(!expired.exists());
        assert!(keep_file.exists());
    }

    #[test]
    fn verified_file_is_published_with_expected_bytes() {
        let scratch = Scratch::new();
        let mount = scratch.mount(false);
        let (staged, mut file) = mount.prepare_upload("new", false).unwrap();
        file.write_all(b"ready").unwrap();
        let verified = Stamp::of(&file).unwrap();
        drop(file);
        mount.commit_upload(staged, &verified).unwrap();
        assert_eq!(fs::read(scratch.0.join("new")).unwrap(), b"ready");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
        let download = mount.prepare_download("new", 1024).unwrap();
        fs::write(scratch.0.join("new"), b"changed").unwrap();
        assert!(mount.download_reader("new", &download.stamp).is_err());
    }
}
