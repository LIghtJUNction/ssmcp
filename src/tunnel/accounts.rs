//! Credentials provisioned by the operator of a LAN receiver.
use std::{
    fs::{self, DirBuilder, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};

use crate::{Result, config::valid_name};

const PREFIX: &str = "ssmcp-lan1.";
const SUFFIX: &str = ".sha256";

pub(crate) struct Accounts(PathBuf);

impl Accounts {
    pub(crate) fn open(path: PathBuf) -> Result<Self> {
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_dir() || !private(&metadata) {
            return Err(
                "LAN accounts directory must be private and owned by the daemon user".into(),
            );
        }
        Ok(Self(path))
    }

    pub(crate) fn create(path: PathBuf) -> Result<Self> {
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        Self::open(path)
    }

    fn record(&self, username: &str) -> Result<PathBuf> {
        if !valid_username(username) {
            return Err("invalid LAN account name".into());
        }
        Ok(self.0.join(format!("{username}{SUFFIX}")))
    }

    pub(crate) fn add(&self, username: &str) -> Result<String> {
        let record = self.record(username)?;
        let mut secret = [0; 32];
        SystemRandom::new()
            .fill(&mut secret)
            .map_err(|_| "cannot generate a LAN account token")?;
        let token = format!("{PREFIX}{username}.{}", BASE64URL_NOPAD.encode(&secret));
        let hash = key(&token);
        let temporary = self.0.join(format!(".{hash}.tmp"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        let result = (|| {
            file.write_all(hash.as_bytes())?;
            file.sync_all()?;
            drop(file);
            // Publish the complete record atomically without replacing an account.
            fs::hard_link(&temporary, &record)
        })();
        let cleanup = fs::remove_file(&temporary);
        result?;
        if let Err(error) = cleanup {
            eprintln!("could not remove a temporary LAN account record: {error}");
        }
        Ok(token)
    }

    pub(crate) fn list(&self) -> Result<Vec<String>> {
        let mut users = Vec::new();
        for entry in fs::read_dir(&self.0)? {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && let Some(name) = entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.strip_suffix(SUFFIX))
                && valid_username(name)
            {
                users.push(name.to_owned());
            }
        }
        users.sort_unstable();
        Ok(users)
    }

    pub(crate) fn revoke(&self, username: &str) -> Result<()> {
        fs::remove_file(self.record(username)?)?;
        Ok(())
    }

    pub(super) fn verify<'a>(&self, token: &'a str) -> Option<(&'a str, String)> {
        let username = token_username(token)?;
        let hash = key(token);
        let record = self.record(username).ok()?;
        let stored = read_private(&record, 64).ok()?;
        crate::constant_time_eq(stored.as_bytes(), hash.as_bytes()).then_some((username, hash))
    }
}

pub(crate) fn read_token(path: &Path, username: &str) -> Result<String> {
    let stored = read_private(path, 128)?;
    let token = stored.trim_end_matches(['\r', '\n']);
    if token_username(token) != Some(username) {
        return Err("LAN token does not belong to the selected account".into());
    }
    Ok(token.to_owned())
}

fn token_username(token: &str) -> Option<&str> {
    let (username, secret) = token.strip_prefix(PREFIX)?.rsplit_once('.')?;
    (valid_username(username)
        && secret.len() == 43
        && BASE64URL_NOPAD
            .decode(secret.as_bytes())
            .is_ok_and(|raw| raw.len() == 32))
    .then_some(username)
}

fn valid_username(username: &str) -> bool {
    username.len() <= 64 && valid_name(username)
}

fn key(token: &str) -> String {
    HEXLOWER.encode(digest::digest(&digest::SHA256, token.as_bytes()).as_ref())
}

fn private(metadata: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid takes no arguments.
        metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

fn read_private(path: &Path, limit: u64) -> io::Result<String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file: File = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || !private(&metadata) || metadata.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid or nonprivate LAN credential file",
        ));
    }
    let mut contents = String::new();
    file.take(limit + 1).read_to_string(&mut contents)?;
    if contents.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "LAN credential file exceeds its limit",
        ));
    }
    Ok(contents)
}
