//! Refresh Android's index for completed files on shared storage.
use std::{fs, io, path::Path};

fn is_media(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    // Exclude ambiguous source extensions such as .ts.
    const MEDIA: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "webp", "bmp", "heic", "heif", "avif", "dng", "mp4", "m4v",
        "mov", "webm", "mkv", "3gp", "3gpp", "avi", "mp3", "m4a", "wav", "ogg", "opus", "flac",
        "aac", "amr", "mid", "midi",
    ];
    MEDIA
        .iter()
        .any(|candidate| ext.eq_ignore_ascii_case(candidate))
}

// Work with the real directory, never the caller's virtual mount name.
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

fn scan_uri(path: &Path) -> io::Result<url::Url> {
    url::Url::from_file_path(path).map_err(|_| io::Error::other("invalid media path"))
}

// The old file no longer exists after an external move. Resolve just its
// parent and never use a replacement file or dangling symlink as a tombstone.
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
    use std::process::{Command, Stdio};

    let Some((root, user)) = shared_file(path) else {
        return Err(io::Error::other(
            "expected a media file on Android shared storage",
        ));
    };
    if !visible(path, root)? {
        return Err(io::Error::other("missing or excluded media file"));
    }
    let status = Command::new("/system/bin/am")
        .args([
            "broadcast",
            "--user",
            user,
            "--async",
            "-a",
            "android.intent.action.MEDIA_SCANNER_SCAN_FILE",
            "-d",
        ])
        .arg(scan_uri(path)?.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(io::Error::other("Android media scan request failed"));
    }
    Ok(())
}

#[cfg(target_os = "android")]
pub(super) fn published(dir: &cap_std::fs::Dir, name: &Path) {
    use std::{
        os::fd::AsRawFd,
        path::PathBuf,
        sync::{OnceLock, mpsc},
        thread,
    };

    if !is_media(name) {
        return;
    }
    let Ok(parent) = fs::read_link(format!("/proc/self/fd/{}", dir.as_raw_fd())) else {
        return;
    };
    let path = parent.join(name);
    if shared_file(&path).is_none() {
        return;
    }

    // One bounded worker per publisher. A slow or unavailable media service
    // must never stall an upload or turn a successful rename into a failure.
    static QUEUE: OnceLock<Option<mpsc::SyncSender<PathBuf>>> = OnceLock::new();
    if let Some(queue) = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<PathBuf>(128);
        thread::Builder::new()
            .name("media-scan".into())
            .spawn(move || {
                for path in rx {
                    let _ = scan(&path, None);
                }
            })
            .ok()?;
        Some(tx)
    }) {
        let _ = queue.try_send(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
