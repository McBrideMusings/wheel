//! The small program beside `wheeld`, for what must not run as `wheeld` itself.
//!
//! `wheeld-tty --refresh-warden` is a command's warden ([`warden`]). It is this program because
//! macOS holds a program it has not run before until it has scanned it, which takes seconds for a
//! file the size of `wheeld`.
//!
//! `wheeld-tty <program> <argv0> [args…]` is the step that gives a new terminal on macOS its
//! controlling terminal. macOS gives a session one only when its leader asks, which posix_spawn
//! cannot do for it. Started as a session leader with the terminal on stdin, it takes it and execs
//! the program.
//!
//! A program of its own, so nothing but the main thread exists at that exec: a signal being
//! delivered on another thread while a process execs kills the new program with SIGILL, and wheeld
//! carries Go's runtime, whose threads send themselves SIGURG from its start. It must never link
//! wheeld's library.

use std::os::unix::process::CommandExt as _;

mod exit_watch;
mod tty_report;
use exit_watch::{wait_exit, watch_exit, ARMED, WARDEN_ARG};
use tty_report::REPORT;

/// Watch the parent that started this process, and when it exits, kill this process's group — the
/// command and everything it started — and with it this process.
fn warden() -> ! {
    // SAFETY: each call takes integers or a descriptor this function made.
    unsafe {
        let parent = libc::getppid();
        // The watch names a pid; the parent check after it is what says that pid is still the
        // process that started this one, and not one handed the pid after wheeld already died.
        let watch = if parent > 1 { watch_exit(parent) } else { None };
        if let Some(watch) = watch.filter(|_| libc::getppid() == parent) {
            println!("{ARMED}");
            wait_exit(watch);
        }
        libc::killpg(libc::getpgrp(), libc::SIGKILL);
        libc::_exit(1)
    }
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    // A terminal's program is an absolute path, so it is never this argument.
    if first.as_deref() == Some(std::ffi::OsStr::new(WARDEN_ARG)) {
        warden();
    }
    let (Some(program), Some(argv0)) = (first, args.next()) else {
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
