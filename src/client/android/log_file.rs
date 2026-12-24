//! Private log rotation, tail reading, and atomic file writes for Android runtime state.
use crate::Result;
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub(in crate::client) fn rotate_log(path: &Path, mut input: impl Read, limit: u64) -> Result<()> {
    fn open(path: &Path) -> io::Result<fs::File> {
        OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(path)
    }

    fn rotated(path: &Path, suffix: &str) -> PathBuf {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        name.into()
    }

    let first = rotated(path, ".1");
    let second = rotated(path, ".2");
    let mut file = open(path)?;
    let mut size = file.metadata()?.len();
    let mut buffer = [0; 8192];
    loop {
        let length = input.read(&mut buffer)?;
        if length == 0 {
            return Ok(());
        }
        let mut data = &buffer[..length];
        while !data.is_empty() {
            if size >= limit {
                drop(file);
                match fs::rename(&first, &second) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
                fs::rename(path, &first)?;
                file = open(path)?;
                size = 0;
            }
            let length = data.len().min((limit - size) as usize);
            file.write_all(&data[..length])?;
            data = &data[length..];
            size += length as u64;
        }
    }
}

pub(super) fn latest_log(path: &Path) -> io::Result<String> {
    const LOG_VIEW_BYTES: u64 = 16 * 1024;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    // Validate the opened file, not the path, before reading any log bytes.
    // SAFETY: geteuid takes no arguments and has no side effects.
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "service log is unavailable",
        ));
    }
    let start = metadata.len().saturating_sub(LOG_VIEW_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(LOG_VIEW_BYTES).read_to_end(&mut bytes)?;
    let complete = if start == 0 {
        &bytes
    } else {
        bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.as_slice(), |newline| &bytes[newline + 1..])
    };
    Ok(String::from_utf8_lossy(complete).into_owned())
}

pub(super) fn nonce() -> Result<String> {
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "random source unavailable")?;
    Ok(data_encoding::HEXLOWER.encode(&bytes))
}

pub(super) fn atomic_write(path: &Path, contents: &[u8], mode: u32) -> Result<()> {
    let temp = path.with_file_name(format!(".ssmcp-{}", nonce()?));
    let result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(mode)
            .open(&temp)?;
        file.write_all(contents)?;
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    Ok(result?)
}
