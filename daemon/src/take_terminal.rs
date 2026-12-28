//! The step that gives a new terminal on macOS its controlling terminal. Its own file, with no
//! dependency on the rest of wheeld, so `wheel-fake-agent` can stand in for `wheeld` in tests of
//! another package.

use std::os::fd::RawFd;

/// The argument that starts `wheeld` as [`take_terminal`]: macOS gives a session a controlling
/// terminal only when its leader asks, which posix_spawn cannot do for it.
pub const TTY_ARG: &str = "--take-terminal";

/// Where [`take_terminal`] says it runs, then why it could not exec.
pub(crate) const REPORT: RawFd = 3;

/// `wheeld --take-terminal <program> <argv0> [args…]`, a session leader with a terminal on stdin:
/// make it the controlling terminal and exec the program.
pub fn take_terminal() -> ! {
    use std::os::unix::process::CommandExt as _;
    let mut args = std::env::args_os().skip(2);
    let (Some(program), Some(argv0)) = (args.next(), args.next()) else {
        std::process::exit(2);
    };
    // SAFETY: writes one byte of a static; the other calls take integers only. Close-on-exec makes
    // the report end at the exec.
    let taken = unsafe {
        libc::write(REPORT, b".".as_ptr().cast(), 1);
        libc::fcntl(REPORT, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::ioctl(0, libc::TIOCSCTTY as _, 0)
    };
    let error = match taken {
        // `exec` gives the program the default SIGPIPE, which Rust had set aside.
        0 => std::process::Command::new(program).arg0(argv0).args(args).exec(),
        _ => std::io::Error::last_os_error(),
    };
    let code = error.raw_os_error().unwrap_or(libc::EINVAL).to_ne_bytes();
    // SAFETY: writes the four bytes of a local array.
    unsafe {
        libc::write(REPORT, code.as_ptr().cast(), code.len());
        libc::_exit(127)
    }
}
