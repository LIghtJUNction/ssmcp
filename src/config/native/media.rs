//! Best-effort media discovery after a successful atomic publication.
#[cfg(not(windows))]
use std::io;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn is_media(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    // Exclude ambiguous source extensions such as .ts.
    const MEDIA: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "webp", "bmp", "heic", "heif", "avif", "dng", "mp4", "m4v",
        "mov", "webm", "mkv", "3gp", "3gpp", "avi", "mp3", "m4a", "wav", "ogg", "opus", "flac",
        "aac", "amr", "mid", "midi", "m4b", "mka", "oga", "ogv", "weba", "aif", "aiff", "m2ts",
        "mts", "3g2", "mpeg", "mpg", "jxl", "tif", "tiff",
    ];
    MEDIA
        .iter()
        .any(|candidate| ext.eq_ignore_ascii_case(candidate))
}

// Work with the real directory, never the caller's virtual mount name.
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
fn shared_file(path: &Path) -> Option<(&Path, &str)> {
    let (volume, rest) = path.to_str()?.strip_prefix("/storage/")?.split_once('/')?;
    let (user, relative) = if volume == "emulated" {
        let (id, relative) = rest.split_once('/')?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        (id, relative)
    } else {
        let (left, right) = volume.split_once('-')?;
        if left.len() != 4
            || right.len() != 4
            || !left
                .bytes()
                .chain(right.bytes())
                .all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        ("current", rest)
    };
    if !is_media(path)
        || relative
            .split('/')
            .any(|s| s.is_empty() || s.starts_with('.'))
        || relative.split('/').next()?.eq_ignore_ascii_case("Android")
    {
        return None;
    }
    Some((path.ancestors().nth(relative.split('/').count())?, user))
}

#[cfg(not(windows))]
fn visible(path: &Path, root: &Path) -> io::Result<bool> {
    for dir in path.ancestors().skip(1) {
        if dir.join(".nomedia").try_exists()? {
            return Ok(false);
        }
        if dir == root {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
fn scan_uri(path: &Path) -> io::Result<url::Url> {
    url::Url::from_file_path(path).map_err(|_| io::Error::other("invalid media path"))
}

// The old file no longer exists after an external move. Resolve just its
// parent and never use a replacement file or dangling symlink as a tombstone.
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
fn missing_path(path: &Path) -> io::Result<std::path::PathBuf> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::other("expected the previous media path"));
    };
    let old = fs::canonicalize(if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    })?
    .join(name);
    match fs::symlink_metadata(&old) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(old),
        Err(e) => Err(e),
        Ok(_) => Err(io::Error::other("previous media path still exists")),
    }
}

#[cfg(target_os = "android")]
pub(crate) fn scan(path: &Path, moved_from: Option<&Path>) -> io::Result<()> {
    let path = fs::canonicalize(path)?;
    if !path.is_file() {
        return Err(io::Error::other("expected an existing media file"));
    }
    request_scan(&path)?;
    if let Some(old) = moved_from {
        request_scan(&missing_path(old)?)?;
    }
    Ok(())
}

#[cfg(target_os = "android")]
fn request_scan(path: &Path) -> io::Result<()> {
    use std::process::Command;

    let Some((root, user)) = shared_file(path) else {
        return Err(io::Error::other(
            "expected a media file on Android shared storage",
        ));
    };
    if !visible(path, root)? {
        return Err(io::Error::other("missing or excluded media file"));
    }
    run(Command::new("/system/bin/am")
        .args([
            "broadcast",
            "--user",
            user,
            "--async",
            "-a",
            "android.intent.action.MEDIA_SCANNER_SCAN_FILE",
            "-d",
        ])
        .arg(scan_uri(path)?.as_str()))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn directory(dir: &cap_std::fs::Dir) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    fs::read_link(format!("/proc/self/fd/{}", dir.as_raw_fd())).ok()
}

#[cfg(target_os = "macos")]
fn directory(dir: &cap_std::fs::Dir) -> Option<PathBuf> {
    use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
    let mut buf = [0u8; libc::PATH_MAX as usize];
    // SAFETY: the live directory owns the fd and F_GETPATH takes a PATH_MAX buffer.
    if unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } == -1 {
        return None;
    }
    let n = buf.iter().position(|&b| b == 0)?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..n])))
}

#[cfg(windows)]
fn directory(dir: &cap_std::fs::Dir) -> Option<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut buf = [0u16; 264];
    // SAFETY: the directory owns the handle; the length is in wide characters.
    let n = unsafe {
        GetFinalPathNameByHandleW(dir.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0)
    } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let dos = buf[..n].strip_prefix(&[92, 92, 63, 92])?;
    // Only local drive paths are representable by this Shell notification.
    if dos.get(1) != Some(&58) {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_wide(dos)))
}

#[cfg(windows)]
fn notify(path: &Path, create: bool) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        SHCNE_CREATE, SHCNE_UPDATEITEM, SHCNF_PATHW, SHChangeNotify,
    };
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    if name.len() > 260 {
        return;
    }
    let event = if create {
        SHCNE_CREATE
    } else {
        SHCNE_UPDATEITEM
    };
    // SAFETY: SHCNF_PATHW uses a NUL-terminated path and no second item.
    unsafe {
        SHChangeNotify(
            event as i32,
            SHCNF_PATHW,
            name.as_ptr().cast(),
            std::ptr::null(),
        )
    }
}

#[cfg(target_os = "linux")]
fn notify(path: &Path, _create: bool) {
    // KIO listens for directory changes on the current user's session bus.
    // Do not start a bus, activate an indexer or disclose a file name to it.
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
        || nix::unistd::Uid::effective().is_root()
    {
        return;
    }
    let Some(parent) = path.parent() else { return };
    let Ok(url) = url::Url::from_directory_path(parent) else {
        return;
    };
    let mut cmd = std::process::Command::new("/usr/bin/dbus-send");
    cmd.args([
        "--session",
        "--type=signal",
        "/",
        "org.kde.KDirNotify.FilesAdded",
    ])
    .arg(format!("string:{url}"));
    let _ = run(&mut cmd);
}

#[cfg(target_os = "macos")]
fn notify(path: &Path, _create: bool) {
    let _ = run(std::process::Command::new("/usr/bin/mdimport")
        .arg("-i")
        .arg(path));
}

#[cfg(not(windows))]
fn run(cmd: &mut std::process::Command) -> io::Result<()> {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(io::Error::other("media notification failed")),
            Ok(None) if start.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::other("media notification timed out"));
            }
        }
    }
}

#[cfg(target_os = "android")]
fn notify(path: &Path, _create: bool) {
    let _ = scan(path, None);
}

fn eligible(path: &Path) -> bool {
    if !path.is_absolute()
        || !is_media(path)
        || path
            .components()
            .any(|s| s.as_os_str().as_encoded_bytes().starts_with(b"."))
    {
        return false;
    }
    #[cfg(target_os = "android")]
    if shared_file(path).is_none() {
        return false;
    }
    true
}

fn refresh(path: &Path, create: bool) {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return;
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if !matches!(visible(path, Path::new("/")), Ok(true)) {
        return;
    }
    #[cfg(windows)]
    if path
        .ancestors()
        .skip(1)
        .any(|d| d.join(".nomedia").try_exists().unwrap_or(true))
    {
        return;
    }
    notify(path, create);
}

pub(super) fn published(dir: &cap_std::fs::Dir, name: &Path, create: bool) {
    use std::{
        sync::{OnceLock, mpsc},
        thread,
    };
    if !is_media(name) {
        return;
    }
    let Some(parent) = directory(dir) else { return };
    let path = parent.join(name);
    if !eligible(&path) {
        return;
    }
    // A delayed second pass on Android covers races with shared-storage
    // rename/close processing. It never holds up the next immediate request.
    static QUEUE: OnceLock<Option<mpsc::SyncSender<(PathBuf, bool)>>> = OnceLock::new();
    if let Some(queue) = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<(PathBuf, bool)>(128);
        thread::Builder::new()
            .name("media-scan".into())
            .spawn(move || {
                #[cfg(target_os = "android")]
                let retry = android_retry_queue();
                for (path, create) in rx {
                    refresh(&path, create);
                    #[cfg(target_os = "android")]
                    if let Some(retry) = &retry {
                        let _ = retry.try_send((std::time::Instant::now(), path));
                    }
                }
            })
            .ok()?;
        Some(tx)
    }) {
        let _ = queue.try_send((path, create));
    }
}

#[cfg(target_os = "android")]
fn android_retry_queue() -> Option<std::sync::mpsc::SyncSender<(std::time::Instant, PathBuf)>> {
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    let (tx, rx) = mpsc::sync_channel::<(Instant, PathBuf)>(128);
    thread::Builder::new()
        .name("media-recheck".into())
        .spawn(move || {
            for (sent, path) in rx {
                thread::sleep(Duration::from_secs(2).saturating_sub(sent.elapsed()));
                refresh(&path, false);
            }
        })
        .ok()?;
    Some(tx)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn only_signal_visible_publications_and_bound_process_errors() {
        use cap_std::{ambient_authority, fs::Dir};
        let root = std::env::temp_dir().join(format!("media-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = Dir::open_ambient_dir(&root, ambient_authority()).unwrap();
        assert_eq!(directory(&dir).unwrap(), root.canonicalize().unwrap());
        for leaf in ["继续 #1.MP4", "a.ogg", "raw.tiff", "hi.MTS"] {
            assert!(eligible(&root.join(leaf)));
        }
        for leaf in ["a.mp4.part", ".x.mp4", ".cache/a.jpg", "file.ts", "a.txt"] {
            assert!(!eligible(&root.join(leaf)));
        }
        assert!(run(&mut std::process::Command::new("/bin/false")).is_err());
        assert!(run(&mut std::process::Command::new("/bin/true")).is_ok());
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn targets_the_storage_owner_and_escapes_uri_delimiters() {
        let path = Path::new("/storage/emulated/10/Download/演示 #1?%.MP4");
        assert_eq!(
            shared_file(path),
            Some((Path::new("/storage/emulated/10"), "10"))
        );
        assert_eq!(
            scan_uri(path).unwrap().as_str(),
            "file:///storage/emulated/10/Download/%E6%BC%94%E7%A4%BA%20%231%3F%25.MP4"
        );
        for name in ["DCIM/1.JPEG", "Music/2.flac", "Movies/3.webm"] {
            assert_eq!(
                shared_file(&Path::new("/storage/ABCD-1234").join(name)),
                Some((Path::new("/storage/ABCD-1234"), "current"))
            );
        }
    }

    #[test]
    fn rejects_hidden_private_staging_and_non_media_paths() {
        for path in [
            "/data/data/app/files/secret.mp4",
            "/transfers/movie.mp4",
            "/storage/emulated/0/Android/data/app/secret.jpg",
            "/storage/emulated/0/android/obb/app/secret.jpg",
            "/storage/emulated/0/.hidden/pic.jpg",
            "/storage/emulated/0/Download/.pic.jpg",
            "/storage/emulated/0/Download/../pic.jpg",
            "/storage/emulated/0/Download/a.mp4.part",
            "/storage/emulated/0/Download/source.zip",
            "/storage/emulated/0/Documents/index.ts",
            "/storage/emulated/0/.ssmcp-edit-temp",
            "/storage/self/primary/pic.jpg",
            "/storage/emulated/other/pic.jpg",
        ] {
            assert!(shared_file(Path::new(path)).is_none(), "{path}");
        }
    }

    #[test]
    fn moved_from_requires_a_missing_leaf_under_an_existing_parent() {
        let root = std::env::temp_dir().join(format!("ssmcp-old-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let old = root.join("previous.mp4");
        assert_eq!(
            missing_path(&old).unwrap(),
            root.canonicalize().unwrap().join("previous.mp4")
        );
        assert!(missing_path(&root.join("missing/clip.mp4")).is_err());
        fs::write(&old, []).unwrap();
        assert!(missing_path(&old).is_err());
        fs::remove_file(&old).unwrap();
        std::os::unix::fs::symlink("missing", &old).unwrap();
        assert!(missing_path(&old).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn respects_nomedia_up_to_the_volume_root() {
        let root = std::env::temp_dir().join(format!("ssmcp-scan-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("Download/subdir/image.png");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        assert!(visible(&file, &root).unwrap());
        for dir in [root.join("Download"), root.clone()] {
            let marker = dir.join(".nomedia");
            fs::write(&marker, []).unwrap();
            assert!(!visible(&file, &root).unwrap());
            fs::remove_file(marker).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }
}
