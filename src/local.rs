use std::{ffi::OsString, fs::File, path::Path, time::Duration};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::{CLIENT_USAGE, Result};

#[cfg(unix)]
#[path = "local/unix.rs"]
mod transport;
#[cfg(windows)]
#[path = "local/windows.rs"]
mod transport;

pub(crate) use transport::{Listener, connect};

pub(crate) const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_FRAME: usize = 1024 * 1024;
const PROTOCOL: &[u8; 8] = b"SSMCP01\n";

#[derive(Deserialize, Serialize)]
pub(crate) struct Publish {
    pub(crate) config: OsString,
    pub(crate) destination: String,
}

impl Publish {
    pub(crate) fn from_args(args: &[OsString]) -> Result<Self> {
        let (config, target) = match args {
            [flag, file, target] if flag == "-F" => (file.into(), target),
            [target] => (crate::config::default_path()?, target),
            _ => return Err(CLIENT_USAGE.into()),
        };
        let destination = target
            .to_str()
            .filter(|target| !target.is_empty() && !target.starts_with('-'))
            .ok_or(CLIENT_USAGE)?;
        Ok(Self {
            config: std::path::absolute(config)?.into_os_string(),
            destination: destination.to_owned(),
        })
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) enum Reply {
    Ready(Vec<String>),
    Error(String),
}

pub(crate) async fn send(
    stream: &mut (impl AsyncWrite + Unpin),
    value: &impl Serialize,
) -> Result<()> {
    let data = serde_json::to_vec(value)?;
    if data.len() > MAX_FRAME {
        return Err("local ssmcp message is too large".into());
    }
    stream.write_all(PROTOCOL).await?;
    stream.write_u32(u32::try_from(data.len())?).await?;
    stream.write_all(&data).await?;
    Ok(())
}

pub(crate) async fn receive<T: DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin),
) -> Result<T> {
    let mut version = [0; PROTOCOL.len()];
    stream.read_exact(&mut version).await?;
    if &version != PROTOCOL {
        return Err("incompatible local ssmcp protocol".into());
    }
    let size = stream.read_u32().await? as usize;
    if size > MAX_FRAME {
        return Err("local ssmcp message is too large".into());
    }
    let mut data = vec![0; size];
    stream.read_exact(&mut data).await?;
    Ok(serde_json::from_slice(&data)?)
}

fn lock(directory: &Path) -> Result<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(directory.join("publisher.lock"))?;
    file.try_lock().map_err(|error| match error {
        std::fs::TryLockError::WouldBlock => "local ssmcpd is already running".into(),
        std::fs::TryLockError::Error(error) => crate::Error::from(error),
    })?;
    Ok(file)
}
