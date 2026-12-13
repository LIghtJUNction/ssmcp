//! Each sudo invocation sends argv, stdio and its own reply socket in one
//! Unix datagram. Parallel commands cannot take each other's streams.
use std::{
    fs::File,
    io, mem,
    os::fd::{AsRawFd, FromRawFd, RawFd},
};
use tokio::{io::Interest, net::UnixDatagram};

pub(super) const MAX_REQUEST: usize = 32 * 1024;
type Descriptors = [RawFd; 4];

#[repr(C)]
struct Control {
    _align: [libc::cmsghdr; 0],
    buf: [u8; 64],
}

pub(super) fn send(socket: RawFd, payload: &[u8], descriptors: Descriptors) -> io::Result<()> {
    let mut iov = libc::iovec {
        iov_base: payload.as_ptr().cast_mut().cast(),
        iov_len: payload.len(),
    };
    let mut ctrl = Control {
        _align: [],
        buf: [0; 64],
    };
    let bytes = mem::size_of::<Descriptors>() as u32;
    // SAFETY: ctrl is aligned for cmsghdr, the sole message is sized below,
    // and both the payload and descriptor array live through sendmsg.
    unsafe {
        let mut msg: libc::msghdr = mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = ctrl.buf.as_mut_ptr().cast();
        msg.msg_controllen = libc::CMSG_SPACE(bytes) as _;
        assert!(msg.msg_controllen as usize <= ctrl.buf.len());
        let header = libc::CMSG_FIRSTHDR(&msg);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(bytes) as _;
        libc::CMSG_DATA(header)
            .cast::<Descriptors>()
            .write_unaligned(descriptors);
        if libc::sendmsg(socket, &msg, libc::MSG_NOSIGNAL) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn receive(socket: RawFd, data: &mut [u8]) -> io::Result<(usize, [File; 4])> {
    let mut ctrl = Control {
        _align: [],
        buf: [0; 64],
    };
    let mut iov = libc::iovec {
        iov_base: data.as_mut_ptr().cast(),
        iov_len: data.len(),
    };
    let mut files = Vec::with_capacity(4);
    // SAFETY: recvmsg writes into live, aligned buffers. Only visit kernel
    // supplied headers and adopt every received fd exactly once, including
    // partial messages, so invalid requests cannot leak descriptors.
    unsafe {
        let mut msg: libc::msghdr = mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = ctrl.buf.as_mut_ptr().cast();
        msg.msg_controllen = ctrl.buf.len() as _;
        let n = libc::recvmsg(
            socket,
            &mut msg,
            libc::MSG_CMSG_CLOEXEC | libc::MSG_DONTWAIT,
        );
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut header = libc::CMSG_FIRSTHDR(&msg);
        while !header.is_null() {
            if (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS {
                let size = (*header).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                let fds = libc::CMSG_DATA(header).cast::<RawFd>();
                for i in 0..size / mem::size_of::<RawFd>() {
                    files.push(File::from_raw_fd(fds.add(i).read_unaligned()));
                }
            }
            header = libc::CMSG_NXTHDR(&msg, header);
        }
        if msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok((
            n as usize,
            files.try_into().map_err(|_| io::ErrorKind::InvalidData)?,
        ))
    }
}

pub(super) async fn next(socket: &UnixDatagram, data: &mut [u8]) -> io::Result<(usize, [File; 4])> {
    socket
        .async_io(Interest::READABLE, || receive(socket.as_raw_fd(), data))
        .await
}

pub(super) fn reply(socket: File, code: u8, reason: &str) {
    let mut data = vec![code];
    data.extend_from_slice(reason.as_bytes());
    // SAFETY: data is valid for the duration of send. Never block the publisher
    // or write to an arbitrary non-socket descriptor supplied as a reply fd.
    unsafe {
        libc::send(
            socket.as_raw_fd(),
            data.as_ptr().cast(),
            data.len(),
            libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
        );
    }
}
