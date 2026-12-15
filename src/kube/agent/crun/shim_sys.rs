//! Linux operations shared with the standalone monitor.
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;

/// Lazily unmount `target` if something is mounted there.
pub(crate) fn unmount(target: &Path) {
    if let Ok(t) = std::ffi::CString::new(target.as_os_str().as_encoded_bytes()) {
        // SAFETY: valid string; failure (not mounted) is fine.
        unsafe { libc::umount2(t.as_ptr(), libc::MNT_DETACH) };
    }
}

/// Accept one connection on `listener` and receive the file descriptor
/// sent over it (crun's console socket hands over the pty master).
pub(crate) fn receive_fd(listener: &std::os::unix::net::UnixListener, timeout_ms: i32) -> std::io::Result<OwnedFd> {
    let mut pfd = libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd.
    if unsafe { libc::poll(&mut pfd, 1, timeout_ms) } <= 0 {
        return Err(std::io::Error::other("timed out waiting for the terminal"));
    }
    let (stream, _) = listener.accept()?;
    let mut buf = [0u8; 256];
    let mut cmsg = [0u8; 64];
    let mut iov = libc::iovec { iov_base: buf.as_mut_ptr().cast(), iov_len: buf.len() };
    // SAFETY: msghdr points at buffers that outlive the call.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cmsg.as_mut_ptr().cast();
    msg.msg_controllen = cmsg.len() as _;
    if unsafe { libc::recvmsg(stream.as_raw_fd(), &mut msg, 0) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: walking the control messages the kernel filled in.
    unsafe {
        let c = libc::CMSG_FIRSTHDR(&msg);
        if !c.is_null() && (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
            let fd = std::ptr::read_unaligned(libc::CMSG_DATA(c) as *const std::os::fd::RawFd);
            return Ok(OwnedFd::from_raw_fd(fd));
        }
    }
    Err(std::io::Error::other("no file descriptor received"))
}
