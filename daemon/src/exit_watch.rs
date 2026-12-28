//! Waiting for a process to exit, and what `wheeld` and a refresh's warden say to each other. The
//! warden is `wheeld-tty`, which links nothing of wheeld's library, so both include this file.

/// The argument that starts `wheeld-tty` as a refresh's warden.
pub(crate) const WARDEN_ARG: &str = "--refresh-warden";

/// What a warden prints once it is watching its parent, so a run never starts unwatched.
pub(crate) const ARMED: &str = "armed";

/// A kqueue that fires when `pid` exits, or None when the system refused the watch.
#[cfg(target_os = "macos")]
pub(crate) unsafe fn watch_exit(pid: libc::pid_t) -> Option<libc::c_int> {
    let kq = libc::kqueue();
    let change = libc::kevent {
        ident: pid as libc::uintptr_t,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // SAFETY: `change` is a `kevent` on this stack, valid for the call.
    (kq >= 0 && libc::kevent(kq, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) == 0)
        .then_some(kq)
}

/// Block until the watch from [`watch_exit`] fires.
#[cfg(target_os = "macos")]
pub(crate) unsafe fn wait_exit(kq: libc::c_int) {
    let mut fired: libc::kevent = std::mem::zeroed();
    while libc::kevent(kq, std::ptr::null(), 0, &mut fired, 1, std::ptr::null()) < 0
        && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
    {}
}

/// A pidfd that becomes readable when `pid` exits, or None when the system refused it.
#[cfg(target_os = "linux")]
pub(crate) unsafe fn watch_exit(pid: libc::pid_t) -> Option<libc::c_int> {
    let fd = libc::syscall(libc::SYS_pidfd_open, pid, 0) as libc::c_int;
    (fd >= 0).then_some(fd)
}

/// Block until the watch from [`watch_exit`] fires.
#[cfg(target_os = "linux")]
pub(crate) unsafe fn wait_exit(fd: libc::c_int) {
    let mut ready = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    // SAFETY: `ready` is a `pollfd` on this stack, valid for the call.
    while libc::poll(&mut ready, 1, -1) < 0
        && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
    {}
}
