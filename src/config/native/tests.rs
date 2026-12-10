use super::*;
use std::{collections::HashSet, fs, path::PathBuf, sync::Arc};

pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new() -> Self {
        let nonce = ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new()).unwrap();
        let path = std::env::temp_dir().join(format!(
            "ssmcp-native-{}-{}",
            std::process::id(),
            data_encoding::HEXLOWER.encode(&nonce.expose())
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub(crate) fn mount(&self, read_only: bool) -> NativeMount {
        NativeMount::open(&self.0, true, read_only).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            if std::thread::panicking() {
                eprintln!("test cleanup failed during unwinding: {error}");
            } else {
                panic!("test cleanup failed: {error}");
            }
        }
    }
}

#[test]
fn large_files_can_be_read_in_bounded_windows_and_appended() {
    let scratch = Scratch::new();
    let original: Vec<u8> = (0..FILE_LIMIT + 123).map(|n| (n % 251) as u8).collect();
    fs::write(scratch.0.join("large.bin"), &original).unwrap();
    let mount = scratch.mount(false);
    assert!(mount.read("large.bin").is_err());
    let first = mount.read_range("large.bin", 0, FILE_LIMIT).unwrap();
    assert_eq!(first.bytes, original[..FILE_LIMIT]);
    assert_eq!(first.size, original.len() as u64);
    let offset = first.offset + first.bytes.len() as u64;
    let last = mount.read_range("large.bin", offset, FILE_LIMIT).unwrap();
    assert_eq!(last.bytes, original[FILE_LIMIT..]);
    let (written, size) = mount.append("large.bin", &[0, 255, 42]).unwrap();
    assert_eq!(written, 3);
    assert_eq!(size, original.len() as u64 + 3);
    assert_eq!(
        mount
            .read_range("large.bin", original.len() as u64, 3)
            .unwrap()
            .bytes,
        [0, 255, 42]
    );
}

#[test]
fn read_windows_validate_limits_eof_and_truncation() {
    let scratch = Scratch::new();
    fs::write(scratch.0.join("note"), "abc").unwrap();
    let mount = scratch.mount(false);
    let eof = mount.read_range("note", 3, 16).unwrap();
    assert!(eof.bytes.is_empty());
    assert_eq!((eof.offset, eof.size), (3, 3));
    for (offset, limit) in [(0, 0), (0, FILE_LIMIT + 1), (4, 1), (u64::MAX, 1)] {
        assert!(mount.read_range("note", offset, limit).is_err());
    }
    fs::write(scratch.0.join("note"), "a").unwrap();
    assert!(mount.read_range("note", 3, 16).is_err());
    assert!(read_range(std::io::Cursor::new(b"a"), 3, 0, 3).is_err());
}

#[test]
fn append_preserves_the_existing_file_and_permissions() {
    let scratch = Scratch::new();
    let path = scratch.0.join("note");
    fs::write(&path, "old\n").unwrap();
    let before = fs::metadata(&path).unwrap();
    let mut existing_handle = fs::File::open(&path).unwrap();
    let mount = scratch.mount(false);
    assert_eq!(
        mount.append("note", "B: 你好🙂\n".as_bytes()).unwrap().0,
        14
    );
    let mut text = String::new();
    existing_handle.read_to_string(&mut text).unwrap();
    assert_eq!(text, "old\nB: 你好🙂\n");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions(),
        before.permissions()
    );
    drop(existing_handle);
}

#[test]
fn independent_mounts_append_without_lost_records() {
    let scratch = Scratch::new();
    fs::write(scratch.0.join("log"), "H: start\n").unwrap();
    let first = Arc::new(scratch.mount(false));
    let second = Arc::new(scratch.mount(false));
    std::thread::scope(|scope| {
        for worker in 0..4 {
            let mount = if worker % 2 == 0 {
                first.clone()
            } else {
                second.clone()
            };
            scope.spawn(move || {
                for record in 0..16 {
                    let text = format!("B: {worker}/{record} 中文🙂\n");
                    mount.append("log", text.as_bytes()).unwrap();
                }
            });
        }
    });
    let text = fs::read_to_string(scratch.0.join("log")).unwrap();
    assert!(text.starts_with("H: start\n"));
    let lines: HashSet<_> = text.lines().collect();
    assert_eq!(text.lines().count(), 65);
    assert_eq!(lines.len(), 65);
    for worker in 0..4 {
        for record in 0..16 {
            assert!(lines.contains(format!("B: {worker}/{record} 中文🙂").as_str()));
        }
    }
}

#[test]
fn append_requires_a_writable_existing_regular_file() {
    let scratch = Scratch::new();
    fs::write(scratch.0.join("note"), "unchanged").unwrap();
    fs::create_dir(scratch.0.join("directory")).unwrap();
    let writable = scratch.mount(false);
    let readonly = scratch.mount(true);
    assert!(readonly.append("note", b"bad").is_err());
    assert!(writable.append("missing", b"bad").is_err());
    assert!(writable.append("directory", b"bad").is_err());
    assert!(writable.append("../note", b"bad").is_err());
    assert!(writable.append("note", &vec![0; FILE_LIMIT + 1]).is_err());
    assert!(!scratch.0.join("missing").exists());
    assert_eq!(fs::read(scratch.0.join("note")).unwrap(), b"unchanged");
}

#[cfg(unix)]
#[test]
fn append_and_range_reads_reject_symlinks_and_fifos() {
    use std::os::unix::{ffi::OsStrExt as _, fs::symlink};
    let scratch = Scratch::new();
    fs::write(scratch.0.join("note"), "unchanged").unwrap();
    symlink("note", scratch.0.join("link")).unwrap();
    let fifo = std::ffi::CString::new(scratch.0.join("fifo").as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let mount = scratch.mount(false);
    for path in ["link", "fifo"] {
        assert!(mount.append(path, b"bad").is_err());
        assert!(mount.read_range(path, 0, 16).is_err());
    }
    assert_eq!(fs::read(scratch.0.join("note")).unwrap(), b"unchanged");
}

#[cfg(unix)]
#[test]
fn unix_read_write_and_directory_traversal_are_independent() {
    use std::os::unix::fs::PermissionsExt as _;
    let scratch = Scratch::new();
    let directory = scratch.0.join("private");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("note"), b"known").unwrap();
    fs::set_permissions(directory.join("note"), fs::Permissions::from_mode(0o600)).unwrap();
    let mount = scratch.mount(false);
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o100)).unwrap();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let can_list = fs::read_dir(&directory).is_ok();
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let can_list = false;
    let known = mount.read("private/note");
    let directory_mount = NativeMount::open(&directory, true, false)
        .and_then(|mount| Ok(mount.read("note")?));
    let file_mount = NativeMount::open(&directory.join("note"), false, false)
        .and_then(|mount| Ok(mount.read("")?));
    let listing = mount.entries("private");
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o600)).unwrap();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let can_traverse = fs::read(directory.join("note")).is_ok();
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let can_traverse = false;
    let blocked = mount.read("private/note");
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(known.unwrap(), b"known");
    assert_eq!(directory_mount.unwrap(), b"known");
    assert_eq!(file_mount.unwrap(), b"known");
    assert_eq!(listing.is_ok(), can_list);
    assert_eq!(blocked.is_ok(), can_traverse);
    if let Err(error) = listing {
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }
    if let Err(error) = blocked {
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }
}

#[cfg(unix)]
#[test]
fn atomic_replace_requires_parent_write_but_append_only_needs_file_write() {
    use std::os::unix::fs::PermissionsExt as _;
    let scratch = Scratch::new();
    let directory = scratch.0.join("readable");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("note"), b"old").unwrap();
    fs::set_permissions(directory.join("note"), fs::Permissions::from_mode(0o600)).unwrap();
    let mount = scratch.mount(false);
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o500)).unwrap();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let can_create = {
        let probe = directory.join("os-access-probe");
        let opened = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe);
        let allowed = opened.is_ok();
        drop(opened);
        if allowed {
            fs::remove_file(probe).unwrap();
        }
        allowed
    };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let can_create = false;
    let replace = mount.write("readable/note", WriteAction::Replace(b"replacement"));
    let create = mount.write("readable/new", WriteAction::Create(b"new"));
    let append = mount.append("readable/note", b"+append");
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(replace.is_ok(), can_create);
    assert_eq!(create.is_ok(), can_create);
    assert!(append.is_ok());
    assert_eq!(
        fs::read(directory.join("note")).unwrap(),
        if can_create {
            b"replacement+append".as_slice()
        } else {
            b"old+append".as_slice()
        }
    );
    assert_eq!(directory.join("new").exists(), can_create);
}

#[cfg(unix)]
#[test]
fn native_mode_reports_publisher_capabilities_and_uses_only_permission_bits() {
    use std::os::unix::fs::PermissionsExt as _;
    let scratch = Scratch::new();
    fs::write(scratch.0.join("note"), b"private").unwrap();
    fs::set_permissions(scratch.0.join("note"), fs::Permissions::from_mode(0o400)).unwrap();
    let mount = scratch.mount(false);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let can_write = fs::OpenOptions::new()
        .write(true)
        .open(scratch.0.join("note"))
        .is_ok();
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let can_write = false;
    let expected_mode = if can_write { 0o600 } else { 0o400 };
    let info = mount.info("note").unwrap();
    assert_eq!(info.mode(), expected_mode);
    assert_eq!(
        serde_json::to_value(info).unwrap()["mode"],
        format!("{expected_mode:04o}")
    );
    assert!(mount.read("note").is_ok());
    assert_eq!(mount.append("note", b"+").is_ok(), can_write);
    fs::set_permissions(scratch.0.join("note"), fs::Permissions::from_mode(0o600)).unwrap();
}

#[cfg(unix)]
#[test]
fn creation_publishes_requested_mode_together_with_complete_contents() {
    use std::os::unix::fs::PermissionsExt as _;
    let scratch = Scratch::new();
    let mount = scratch.mount(false);
    mount
        .create_with_mode("note", b"complete", Some(0o400))
        .unwrap();
    assert_eq!(fs::read(scratch.0.join("note")).unwrap(), b"complete");
    assert_eq!(
        fs::metadata(scratch.0.join("note"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o400
    );
    assert!(
        mount
            .create_with_mode("note", b"changed", Some(0o600))
            .is_err()
    );
    assert!(
        mount
            .create_with_mode("invalid", b"bad", Some(0o4755))
            .is_err()
    );
    assert!(!scratch.0.join("invalid").exists());
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
}
