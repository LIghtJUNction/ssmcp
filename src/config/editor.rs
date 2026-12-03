mod mounts;

use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, BufRead, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

use serde::Deserialize;

use super::{Config, SYSTEM_PATH, default_path};
use crate::Result;

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const MAX_REQUEST_BYTES: u64 = 14 * MAX_CONFIG_BYTES + 1024;

#[derive(Deserialize)]
struct Update {
    original: Option<String>,
    contents: String,
}

pub(crate) fn run(action: &OsString, scope: &[OsString]) -> Result<()> {
    let path = match scope {
        [] => default_path()?,
        [flag] if flag == "--system" => Path::new(SYSTEM_PATH).to_owned(),
        _ => {
            return Err(
                "Usage: ssmcp config <read | save | tree | mount | resource> [--system]".into(),
            );
        }
    };
    if action == "read" {
        println!("{}", serde_json::to_string(&read(&path)?)?);
    } else if action == "tree" {
        println!("{}", mounts::inspect(&path)?);
    } else if action == "resource" {
        mounts::add_resource(&path, request()?)?;
        println!("{}", mounts::inspect(&path)?);
    } else if action == "mount" {
        let operation = request()?;
        mounts::edit(&path, operation)?;
        println!("{}", mounts::inspect(&path)?);
    } else if action == "save" {
        let update: Update = request()?;
        if update.contents.len() as u64 > MAX_CONFIG_BYTES {
            return Err("configuration exceeds 1 MiB".into());
        }
        // Validate the document without evaluating imports or environment values.
        Config::parse(&path, &update.contents)?;
        save(&path, update)?;
    } else {
        return Err(
            "Usage: ssmcp config <read | save | tree | mount | resource> [--system]".into(),
        );
    }
    Ok(())
}

fn request<T: serde::de::DeserializeOwned>() -> Result<T> {
    let mut input = String::new();
    io::stdin()
        .lock()
        .take(MAX_REQUEST_BYTES)
        .read_line(&mut input)?;
    if !input.ends_with('\n') {
        return Err("incomplete or oversized configuration update".into());
    }
    Ok(serde_json::from_str(&input)?)
}

fn read(path: &Path) -> Result<Option<String>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    let mut contents = String::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_string(&mut contents)?;
    if contents.len() as u64 > MAX_CONFIG_BYTES {
        return Err("configuration exceeds 1 MiB".into());
    }
    Ok(Some(contents))
}

fn save(path: &Path, update: Update) -> Result<()> {
    let resolved;
    let path = if path.is_symlink() {
        resolved = path.canonicalize()?;
        &resolved
    } else {
        path
    };
    let directory = path
        .parent()
        .ok_or("configuration has no parent directory")?;
    fs::create_dir_all(directory)?;

    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path.with_extension("toml.lock"))?;
    lock.lock()?;
    if read(path)? != update.original {
        return Err("configuration changed on disk; reload before saving".into());
    }

    let mut nonce = [0; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
        .map_err(|_| "cannot create a temporary file name")?;
    let temp = directory.join(format!(
        ".ssmcp-{}.tmp",
        data_encoding::HEXLOWER.encode(&nonce)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = (|| {
        file.write_all(update.contents.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    Ok(result?)
}
