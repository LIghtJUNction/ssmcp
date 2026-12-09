mod mounts;

use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, BufRead, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::ExitCode,
};

use serde::Deserialize;

use super::{Config, SYSTEM_PATH, default_path};
use crate::Result;

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const MAX_REQUEST_BYTES: u64 = 14 * MAX_CONFIG_BYTES + 1024;
const USAGE: &str = "Usage: ssmcp config <read | save | tree | mount | resource> [--system]";

#[derive(Deserialize)]
struct Update {
    original: Option<String>,
    contents: String,
}

pub(crate) fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

pub(crate) fn run(action: &OsString, scope: &[OsString]) -> Result<ExitCode> {
    if (action == "-h" || action == "--help") && scope.is_empty() {
        println!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    if !matches!(
        action.to_str(),
        Some("read" | "save" | "tree" | "mount" | "resource")
    ) {
        return Ok(usage());
    }
    let path = match scope {
        [] => default_path()?,
        [flag] if flag == "--system" => Path::new(SYSTEM_PATH).to_owned(),
        _ => return Ok(usage()),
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
        Config::parse_with_dropins(&path, &update.contents)?;
        save(&path, update)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn request<T: serde::de::DeserializeOwned>() -> Result<T> {
    request_from(io::stdin().lock())
}

fn request_from<T: serde::de::DeserializeOwned>(reader: impl BufRead) -> Result<T> {
    let mut reader = reader.take(MAX_REQUEST_BYTES + 1);
    let mut input = String::new();
    loop {
        let count = reader.read_line(&mut input)?;
        if input.len() as u64 > MAX_REQUEST_BYTES {
            return Err("configuration update exceeds its size limit".into());
        }
        match serde_json::from_str(&input) {
            Ok(value) => return Ok(value),
            Err(error) if count > 0 && error.is_eof() => continue,
            Err(error) => return Err(error.into()),
        }
    }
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

#[cfg(test)]
mod tests {
    use super::{MAX_REQUEST_BYTES, Update, request_from};
    use std::io::{self, BufRead, Read};

    #[test]
    fn requests_accept_compact_pretty_and_eof_json() {
        for input in [
            "{\"original\":null,\"contents\":\"[mounts]\\n\"}\n",
            "{\n  \"original\": null,\n  \"contents\": \"[mounts]\\n\"\n}\n",
            "{\"original\":null,\"contents\":\"[mounts]\\n\"}",
        ] {
            let update: Update = request_from(input.as_bytes()).unwrap();
            assert_eq!(update.original, None);
            assert_eq!(update.contents, "[mounts]\n");
        }
    }

    struct OpenPipe(&'static [u8]);

    impl Read for OpenPipe {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            let bytes = self.fill_buf()?;
            let count = output.len().min(bytes.len());
            output[..count].copy_from_slice(&bytes[..count]);
            self.consume(count);
            Ok(count)
        }
    }

    impl BufRead for OpenPipe {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            if self.0.is_empty() {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            Ok(self.0)
        }

        fn consume(&mut self, count: usize) {
            self.0 = &self.0[count..];
        }
    }

    #[test]
    fn complete_request_does_not_wait_for_stdin_to_close() {
        let update: Update =
            request_from(OpenPipe(b"{\"original\":null,\"contents\":\"\"}\n")).unwrap();
        assert!(update.contents.is_empty());
    }

    #[test]
    fn requests_reject_malformed_and_incomplete_json() {
        for input in [
            "",
            " \n",
            "{\n",
            "{\"contents\":",
            "{\ninvalid\n",
            "{} extra\n",
        ] {
            assert!(
                request_from::<Update>(input.as_bytes()).is_err(),
                "{input:?}"
            );
        }
    }

    #[test]
    fn request_limit_applies_across_lines() {
        let mut input = vec![b' '; MAX_REQUEST_BYTES as usize + 1];
        input[1024] = b'\n';
        let error = match request_from::<Update>(input.as_slice()) {
            Ok(_) => panic!("oversized request was accepted"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("size limit"), "{error}");
    }
}
