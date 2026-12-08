//! Handle-based identity; keep all 128 file-ID bits for ReFS as well as NTFS.
use std::{ffi::c_void, fs::File, io, mem::size_of, os::windows::io::AsRawHandle};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    volume: u64,
    file: [u8; 16],
    changed: i64,
}

impl Identity {
    pub(super) fn of(file: &File) -> io::Result<Self> {
        let mut identity = FileIdInfo::default();
        let mut basic = FileBasicInfo::default();
        // SAFETY: the borrowed file keeps its handle alive. Both output buffers
        // have the documented C layout and exact size for their information class.
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                18, // FileIdInfo
                (&mut identity as *mut FileIdInfo).cast(),
                size_of::<FileIdInfo>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: same live handle; FileBasicInfo matches class 0 and buffer size.
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                0, // FileBasicInfo
                (&mut basic as *mut FileBasicInfo).cast(),
                size_of::<FileBasicInfo>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            volume: identity.volume,
            file: identity.file,
            changed: basic.changed,
        })
    }
}

// https://learn.microsoft.com/windows/win32/api/winbase/ns-winbase-file_id_info
#[repr(C)]
#[derive(Default)]
struct FileIdInfo {
    volume: u64,
    file: [u8; 16],
}

// https://learn.microsoft.com/windows/win32/api/winbase/ns-winbase-file_basic_info
#[repr(C)]
#[derive(Default)]
struct FileBasicInfo {
    created: i64,
    accessed: i64,
    written: i64,
    changed: i64,
    attributes: u32,
}

const _: () = assert!(size_of::<FileIdInfo>() == 24);
const _: () = assert!(size_of::<FileBasicInfo>() == 40);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandleEx(
        file: *mut c_void,
        class: i32,
        information: *mut c_void,
        size: u32,
    ) -> i32;
}
