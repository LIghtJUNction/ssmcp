//! Resolve the portable hostname placeholder without exposing machine identifiers.
use super::{open_private, prepare_private_directory};
use crate::{
    Result,
    config::{HOSTNAME_PUBLISHER, valid_publisher},
};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    time::{Duration, Instant},
};

fn usable_hostname(value: &str) -> Option<&str> {
    let lower = value.to_ascii_lowercase();
    (valid_publisher(value)
        && !matches!(
            lower.as_str(),
            "localhost"
                | "localhost.localdomain"
                | "local"
                | "android"
                | "unknown"
                | "default"
                | "none"
                | "device"
                | "my-device"
                | "phone"
        )
        && !lower.starts_with("localhost.")
        && value.parse::<std::net::IpAddr>().is_err())
    .then_some(value)
}

fn valid_fallback(value: &str) -> bool {
    value.strip_prefix("device-").is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn nonce() -> Result<String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "cannot generate local publisher name")?;
    Ok(data_encoding::HEXLOWER.encode(&bytes))
}

fn fallback(directory: &Path) -> Result<String> {
    let state = directory
        .parent()
        .ok_or("missing SSMCP state root")?
        .join("device-identity");
    fs::create_dir_all(directory.parent().ok_or("missing SSMCP state root")?)?;
    prepare_private_directory(&state)?;
    let path = state.join("publisher-name");
    let lock = open_private(&path.with_extension("lock"), true)?;
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err("local publisher identity is busy; retry shortly".into());
            }
            Err(fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    match open_private(&path, false) {
        Ok(file) => {
            let mut value = String::new();
            file.take(80).read_to_string(&mut value)?;
            if valid_fallback(&value) {
                return Ok(value);
            }
            return Err("invalid local publisher name; inspect the private device-identity/publisher-name or set publisher_name explicitly".into());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    let name = format!("device-{}", nonce()?);
    let temp = state.join(format!("{}.tmp", nonce()?));
    let result = (|| -> Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(name.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &path)?;
        #[cfg(unix)]
        fs::File::open(&state)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result?;
    Ok(name)
}

pub(super) fn resolve(configured: Option<&str>, directory: &Path) -> Result<Option<String>> {
    // Never use an environment variable supplied by a launched shell or a device serial.
    let hostname = hostname::get()
        .ok()
        .and_then(|value| value.into_string().ok());
    resolve_with(configured, directory, hostname.as_deref())
}

fn resolve_with(
    configured: Option<&str>,
    directory: &Path,
    hostname: Option<&str>,
) -> Result<Option<String>> {
    match configured {
        Some(HOSTNAME_PUBLISHER) => Ok(Some(match hostname.and_then(usable_hostname) {
            Some(hostname) => hostname.to_owned(),
            None => fallback(directory)?,
        })),
        Some(value) if valid_publisher(value) => Ok(Some(value.to_owned())),
        Some(_) => Err("invalid publisher_name; use ${HOSTNAME} or a valid device name".into()),
        None => Ok(None), // Preserve the pre-existing unnamed relay contract.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hostname_binding_is_runtime_and_fallback_is_private_and_stable() {
        let state = std::env::temp_dir().join(format!("ssmcp-identity-{}", nonce().unwrap()));
        fs::create_dir(&state).unwrap();
        let directory = state.join("oauth");
        let resolve = |name| resolve_with(Some(HOSTNAME_PUBLISHER), &directory, name);
        assert_eq!(
            resolve(Some("workstation-a")).unwrap().as_deref(),
            Some("workstation-a")
        );
        assert_eq!(
            resolve(Some("workstation-b")).unwrap().as_deref(),
            Some("workstation-b")
        );
        assert!(!state.join("device-identity").exists());
        assert_eq!(
            resolve_with(Some("my-phone"), &directory, Some("localhost"))
                .unwrap()
                .as_deref(),
            Some("my-phone")
        );
        assert_eq!(resolve_with(None, &directory, None).unwrap(), None);
        let (a, b) = std::thread::scope(|scope| {
            let a = scope.spawn(|| resolve(Some("localhost")));
            let b = scope.spawn(|| resolve(None));
            (a.join().unwrap(), b.join().unwrap())
        });
        let a = a.unwrap().unwrap();
        assert!(valid_fallback(&a));
        assert_eq!(b.unwrap().as_deref(), Some(a.as_str()));
        for value in [
            "",
            "localhost.localdomain",
            "ANDROID",
            "default",
            "my/phone",
            "127.0.0.1",
            "手机",
        ] {
            assert_eq!(resolve(Some(value)).unwrap().as_deref(), Some(a.as_str()));
        }
        let other_state = state.join("separate-device");
        let other = resolve_with(
            Some(HOSTNAME_PUBLISHER),
            &other_state.join("oauth"),
            Some("localhost"),
        )
        .unwrap()
        .unwrap();
        assert!(valid_fallback(&other));
        assert_ne!(other, a);
        let path = state.join("device-identity/publisher-name");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), a);
        fs::write(&path, "invalid").unwrap();
        assert!(resolve(None).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "invalid");
        fs::remove_dir_all(state).unwrap();
    }
}
