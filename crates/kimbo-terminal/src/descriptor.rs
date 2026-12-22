//! The flags of a pane's terminal descriptor.

use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};

use crate::terminal::SpawnError;

/// Closes `master` in every program the app itself starts.
pub(crate) fn set_cloexec(master: RawFd) -> Result<(), SpawnError> {
    // SAFETY: `F_SETFD` touches no memory, and a closed descriptor is an error.
    let ret = unsafe { libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC) };
    if ret < 0 {
        return Err(SpawnError::Fcntl(
            "F_SETFD FD_CLOEXEC",
            io::Error::last_os_error(),
        ));
    }
    Ok(())
}

/// Makes reads of `master` return at once, for `try_read`.
pub(crate) fn set_nonblocking(master: &OwnedFd) -> Result<(), SpawnError> {
    let fd = master.as_raw_fd();
    // SAFETY: `fd` is open: it is held by `master`, borrowed for the call.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(SpawnError::Fcntl("F_GETFL", io::Error::last_os_error()));
    }
    // SAFETY: `fd` is open: it is held by `master`, borrowed for the call.
    let ret = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if ret < 0 {
        return Err(SpawnError::Fcntl(
            "F_SETFL O_NONBLOCK",
            io::Error::last_os_error(),
        ));
    }
    Ok(())
}
