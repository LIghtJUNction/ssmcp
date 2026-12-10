//! The publisher's access is decided by the kernel, on the selected inode.

use super::*;

#[cfg(any(target_os = "linux", target_os = "android"))]
use std::os::fd::AsRawFd as _;

pub(super) fn directory(dir: &Dir) -> io::Result<u16> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        effective_permissions(dir.as_raw_fd())
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        metadata_permissions(&dir.dir_metadata()?)
    }
}

pub(super) fn file(file: &File) -> io::Result<u16> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        effective_permissions(file.as_raw_fd())
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        metadata_permissions(&file.metadata()?)
    }
}

pub(super) fn entry(dir: &Dir, name: &Path) -> io::Result<(Metadata, u16)> {
    let metadata = dir.symlink_metadata(name)?;
    if !metadata.is_file() && !metadata.is_dir() {
        // Info rejects special files. Do not open devices, FIFOs or links.
        return Ok((metadata, 0));
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use cap_std::fs::OpenOptionsExt as _;
        let mut options = OpenOptions::new();
        options.read(true).custom_flags(libc::O_PATH);
        options.follow(FollowSymlinks::No);
        // Pin the node before inspecting either its metadata or permissions.
        // O_PATH also works when neither reading nor writing is allowed.
        let handle = dir.open_with(name, &options)?;
        let metadata = handle.metadata()?;
        if !metadata.is_file() && !metadata.is_dir() {
            return Ok((metadata, 0));
        }
        let mode = file(&handle)?;
        Ok((metadata, mode))
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let mode = metadata_permissions(&metadata)?;
        Ok((metadata, mode))
    }
}

pub(super) fn require(available: u16, required: u16) -> io::Result<()> {
    if available & required == required {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "permission denied",
        ))
    }
}

/// Use effective credentials and capabilities, POSIX ACLs and mount flags.
/// Exported mode is an additional limit applied by the virtual filesystem.
#[cfg(target_os = "linux")]
fn effective_permissions(fd: libc::c_int) -> io::Result<u16> {
    let mut mode = 0;
    for (bit, access) in [(0o4, libc::R_OK), (0o2, libc::W_OK), (0o1, libc::X_OK)] {
        // SAFETY: fd is borrowed from a live File/Dir for this call, and the
        // empty C string is valid. AT_EMPTY_PATH checks that exact inode;
        // AT_EACCESS asks for the credentials used by actual IO/exec.
        let result = unsafe {
            libc::syscall(
                libc::SYS_faccessat2,
                fd,
                c"".as_ptr(),
                access,
                libc::AT_EMPTY_PATH | libc::AT_EACCESS,
            )
        };
        if result == 0 {
            mode |= bit;
            continue;
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EACCES | libc::EPERM | libc::EROFS) => {}
            Some(libc::ENOSYS | libc::EINVAL) => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "native access checks require faccessat2 with AT_EMPTY_PATH and AT_EACCESS",
                ));
            }
            _ => return Err(error),
        }
    }
    Ok(mode)
}

#[cfg(target_os = "android")]
fn effective_permissions(fd: libc::c_int) -> io::Result<u16> {
    android_permissions(fd)
}

// Android app filters can terminate a process that calls faccessat2. Use the
// supported faccessat syscall on our own pinned descriptor instead, but only
// when its real-credential check is equivalent to actual filesystem access.
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
fn android_permissions(fd: libc::c_int) -> io::Result<u16> {
    let status = std::fs::read_to_string("/proc/thread-self/status").map_err(|error| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("native access checks require current thread credentials: {error}"),
        )
    })?;
    require_matching_access_credentials(&status)?;
    let path = std::ffi::CString::new(format!("/proc/thread-self/fd/{fd}"))
        .expect("numeric descriptor path contains no NUL");
    let check = |access: libc::c_int| {
        // SAFETY: path is a valid C string and fd remains borrowed for this
        // synchronous call. The proc link resolves the inode and mount held by
        // that descriptor, even if its original name was replaced or removed.
        unsafe { libc::syscall(libc::SYS_faccessat, libc::AT_FDCWD, path.as_ptr(), access) }
    };
    if check(libc::F_OK) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "native access checks require the current thread's descriptor path: {}",
                io::Error::last_os_error()
            ),
        ));
    }
    let mut mode = 0;
    for (bit, access) in [(0o4, libc::R_OK), (0o2, libc::W_OK), (0o1, libc::X_OK)] {
        if check(access) == 0 {
            mode |= bit;
            continue;
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EACCES | libc::EPERM | libc::EROFS) => {}
            _ => return Err(error),
        }
    }
    Ok(mode)
}

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
fn require_matching_access_credentials(status: &str) -> io::Result<()> {
    let unsupported = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "native access checks require matching real, effective and filesystem credentials",
        )
    };
    let field = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .ok_or_else(unsupported)
    };
    let ids = |name: &str| -> io::Result<Vec<u32>> {
        let ids = field(name)?
            .split_whitespace()
            .map(str::parse::<u32>)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| unsupported())?;
        if ids.len() != 4 || ids[0] != ids[1] || ids[0] != ids[3] {
            return Err(unsupported());
        }
        Ok(ids)
    };
    let uid = ids("Uid:")?[0];
    ids("Gid:")?;
    let effective = u64::from_str_radix(field("CapEff:")?.trim(), 16).map_err(|_| unsupported())?;
    let permitted = u64::from_str_radix(field("CapPrm:")?.trim(), 16).map_err(|_| unsupported())?;
    // access() uses permitted capabilities for root and clears capabilities
    // for ordinary users. These conditions make that match the caller's
    // effective set. Supplementary groups are unchanged by faccessat.
    if (uid == 0 && effective != permitted) || (uid != 0 && effective != 0) {
        return Err(unsupported());
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn metadata_permissions(meta: &Metadata) -> io::Result<u16> {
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::tests::Scratch;
    use super::*;
    use std::{
        fs,
        os::unix::{ffi::OsStrExt as _, fs::PermissionsExt as _, process::CommandExt as _},
        process::Command,
    };

    #[test]
    fn kernel_access_matches_real_io_even_with_empty_dac_bits() {
        let scratch = Scratch::new();
        let path = scratch.0.join("note");
        fs::write(&path, b"private").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        // A privileged process may really have r/w here. An ordinary process
        // does not. Neither has x on a regular file with all x bits absent.
        let readable = fs::File::open(&path).is_ok();
        let writable = fs::OpenOptions::new().write(true).open(&path).is_ok();
        let mount = scratch.mount(false);
        let info = mount.info("note").unwrap();
        let read = mount.read("note");
        let append = mount.append("note", b"+");
        let (dir, name) = mount.file_location("note").unwrap();
        let executable = open_regular(&dir, name, Access::Execute);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(info.mode() & 0o400 != 0, readable);
        assert_eq!(info.mode() & 0o200 != 0, writable);
        assert_eq!(info.mode() & 0o111, 0);
        assert_eq!(read.is_ok(), readable);
        assert_eq!(append.is_ok(), writable);
        assert_eq!(
            executable.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn permission_checks_stay_with_the_pinned_inode() {
        use cap_std::fs::OpenOptionsExt as _;
        let scratch = Scratch::new();
        let path = scratch.0.join("note");
        fs::write(&path, b"original").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let mount = scratch.mount(false);
        let mut options = OpenOptions::new();
        options.read(true).custom_flags(libc::O_PATH);
        options.follow(FollowSymlinks::No);
        let pinned = mount.root.open_with("note", &options).unwrap();
        fs::rename(&path, scratch.0.join("original")).unwrap();
        fs::write(&path, b"replacement").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(file(&pinned).unwrap() & 0o1, 0);
        assert_eq!(
            android_permissions(pinned.as_raw_fd()).unwrap(),
            file(&pinned).unwrap()
        );
        assert_eq!(mount.info("note").unwrap().mode() & 0o100, 0o100);
    }

    #[test]
    fn kernel_acl_grants_and_denials_match_the_publisher_identity() {
        const CHILD: &str = "SSMCP_NATIVE_ACL_TEST_DIRECTORY";
        if let Some(path) = std::env::var_os(CHILD) {
            use cap_std::fs::OpenOptionsExt as _;
            let mount = NativeMount::open(Path::new(&path), true, false).unwrap();
            assert_eq!(mount.info("grant").unwrap().mode() & 0o700, 0o400);
            assert_eq!(mount.read("grant").unwrap(), b"ACL grant");
            assert!(mount.append("grant", b"no").is_err());
            assert_eq!(mount.info("deny").unwrap().mode() & 0o700, 0);
            assert!(mount.read("deny").is_err());
            assert!(mount.append("deny", b"no").is_err());
            let mut options = OpenOptions::new();
            options.read(true).custom_flags(libc::O_PATH);
            options.follow(FollowSymlinks::No);
            for name in ["grant", "deny"] {
                let pinned = mount.root.open_with(name, &options).unwrap();
                assert_eq!(
                    android_permissions(pinned.as_raw_fd()).unwrap(),
                    file(&pinned).unwrap()
                );
            }
            println!("SSMCP_NATIVE_ACL_IDENTITY_OK");
            return;
        }
        // Credential changes are confined to a new test process; never change
        // credentials inside the multithreaded parent test harness.
        if unsafe { libc::geteuid() } != 0 {
            eprintln!("ACL identity regression requires a root test runner");
            return;
        }
        let scratch = Scratch::new();
        fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o711)).unwrap();
        for (name, named, group, other) in [("grant", 4, 0, 0), ("deny", 0, 6, 6)] {
            let path = scratch.0.join(name);
            fs::write(
                &path,
                if name == "grant" {
                    b"ACL grant"
                } else {
                    b"ACL deny!"
                },
            )
            .unwrap();
            // Linux POSIX ACL xattr v2: owner, named user, group, mask, other.
            let mut acl = 2u32.to_le_bytes().to_vec();
            for (tag, permissions, id) in [
                (0x01u16, 0u16, u32::MAX),
                (0x02, named, 65534),
                (0x04, group, u32::MAX),
                (0x10, named | group, u32::MAX),
                (0x20, other, u32::MAX),
            ] {
                acl.extend(tag.to_le_bytes());
                acl.extend(permissions.to_le_bytes());
                acl.extend(id.to_le_bytes());
            }
            let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
            // SAFETY: both strings and the ACL byte slice live for this call.
            let result = unsafe {
                libc::setxattr(
                    path.as_ptr(),
                    c"system.posix_acl_access".as_ptr(),
                    acl.as_ptr().cast(),
                    acl.len(),
                    0,
                )
            };
            assert_eq!(result, 0, "set ACL: {}", io::Error::last_os_error());
        }
        // Build directories need not be searchable by the unprivileged child.
        let harness = scratch.0.join("acl-test");
        fs::copy(std::env::current_exe().unwrap(), &harness).unwrap();
        fs::set_permissions(&harness, fs::Permissions::from_mode(0o755)).unwrap();
        let output = Command::new(harness)
            .args([
                "--exact",
                "config::native::permissions::tests::kernel_acl_grants_and_denials_match_the_publisher_identity",
                "--nocapture",
            ])
            .env(CHILD, &scratch.0)
            .uid(65534)
            .gid(65534)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}{stderr}");
        assert!(
            stdout.contains("SSMCP_NATIVE_ACL_IDENTITY_OK"),
            "ACL child did not run the expected regression: {stdout}{stderr}"
        );
    }
}
