use std::{env, ffi::c_void, fs, io, path::PathBuf, ptr, time::Duration};

use data_encoding::HEXLOWER;
use ring::rand::{SecureRandom, SystemRandom};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_BUSY, LocalFree},
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
};

use crate::Result;

fn directory() -> Result<PathBuf> {
    let appdata = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("LOCALAPPDATA is unavailable")?;
    Ok(appdata.join("ssmcp"))
}

fn pipe(name: &str, first: bool) -> io::Result<NamedPipeServer> {
    // A protected DACL gives access to the pipe owner. Reject remote clients separately.
    let sddl: Vec<u16> = "D:P(A;;GA;;;OW)".encode_utf16().chain([0]).collect();
    let mut descriptor = ptr::null_mut();
    // SAFETY: The SDDL is NUL-terminated and the output pointer is valid for the call.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    // SAFETY: The attributes and allocated descriptor remain valid until the pipe is created.
    let result = unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(
                name,
                (&mut attributes as *mut SECURITY_ATTRIBUTES).cast::<c_void>(),
            )
    };
    // SAFETY: Windows allocated the descriptor with LocalAlloc on successful conversion.
    unsafe { LocalFree(descriptor) };
    result
}

pub(crate) struct Listener {
    pipe: NamedPipeServer,
    name: String,
    endpoint: PathBuf,
    _lock: fs::File,
}

impl Listener {
    pub(crate) fn bind() -> Result<Self> {
        let directory = directory()?;
        fs::create_dir_all(&directory)?;
        let lock = super::lock(&directory)?;
        let mut nonce = [0; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "cannot generate local pipe name")?;
        let name = format!(r"\\.\pipe\ssmcp-{}", HEXLOWER.encode(&nonce));
        let pipe = pipe(&name, true)?;
        let endpoint = directory.join("publisher.pipe");
        let pending = directory.join("publisher.pipe.new");
        fs::write(&pending, &name)?;
        fs::rename(pending, &endpoint)?;
        Ok(Self {
            pipe,
            name,
            endpoint,
            _lock: lock,
        })
    }

    pub(crate) async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        self.pipe.connect().await?;
        let next = pipe(&self.name, false)?;
        Ok(std::mem::replace(&mut self.pipe, next))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.endpoint);
    }
}

pub(crate) async fn connect() -> Result<NamedPipeClient> {
    let name = fs::read_to_string(directory()?.join("publisher.pipe"))?;
    tokio::time::timeout(super::TIMEOUT, async {
        loop {
            match ClientOptions::new().open(&name) {
                Ok(pipe) => return Ok(pipe),
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(error) => return Err(error.into()),
            }
        }
    })
    .await?
}
