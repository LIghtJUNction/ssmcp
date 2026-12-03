use std::{
    env,
    fs::{self, DirBuilder},
    io::{self, ErrorKind},
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt},
    path::PathBuf,
};

use rustix::process::geteuid;
use tokio::net::{UnixListener, UnixStream};

use crate::Result;

fn directory(create: bool) -> Result<PathBuf> {
    let uid = geteuid().as_raw();
    let path = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map_or_else(
            || env::temp_dir().join(format!("ssmcp-{uid}")),
            |path| path.join("ssmcp"),
        );
    if create
        && let Err(error) = DirBuilder::new().mode(0o700).create(&path)
        && error.kind() != ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    let info = fs::symlink_metadata(&path)?;
    if !info.is_dir() || info.uid() != uid || info.mode() & 0o077 != 0 {
        return Err(format!(
            "{} must be a private directory owned by this user",
            path.display()
        )
        .into());
    }
    Ok(path)
}

pub(crate) struct Listener {
    socket: UnixListener,
    path: PathBuf,
    _lock: fs::File,
}

impl Listener {
    pub(crate) fn bind() -> Result<Self> {
        let directory = directory(true)?;
        let lock = super::lock(&directory)?;
        let path = directory.join("publisher.sock");
        match fs::symlink_metadata(&path) {
            Ok(info) if info.file_type().is_socket() => fs::remove_file(&path)?,
            Ok(_) => return Err(format!("{} is not a socket", path.display()).into()),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let socket = UnixListener::bind(&path)?;
        Ok(Self {
            socket,
            path,
            _lock: lock,
        })
    }

    pub(crate) async fn accept(&mut self) -> io::Result<UnixStream> {
        self.socket.accept().await.map(|(stream, _)| stream)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub(crate) async fn connect() -> Result<UnixStream> {
    Ok(UnixStream::connect(directory(false)?.join("publisher.sock")).await?)
}
