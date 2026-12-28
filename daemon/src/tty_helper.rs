//! `wheeld-tty <program> <argv0> [args…]`: the step that gives a new terminal on macOS its
//! controlling terminal. macOS gives a session one only when its leader asks, which posix_spawn
//! cannot do for it. Started as a session leader with the terminal on stdin, it takes it and execs
//! the program.
//!
//! A program of its own, so nothing but the main thread exists at that exec: a signal being
//! delivered on another thread while a process execs kills the new program with SIGILL, and wheeld
//! carries Go's runtime, whose threads send themselves SIGURG from its start. It must never link
//! wheeld's library.

use std::os::unix::process::CommandExt as _;

mod tty_report;
use tty_report::REPORT;

fn main() {
    let mut args = std::env::args_os().skip(1);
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
