//! Bounded shell commands: each runs with `/bin/sh -c` in its own process group, is killed at its
//! limit or when cancelled, and keeps at most [`OUTPUT_CAP`] bytes of each stream. The guard,
//! `wheel-commands __guard`, ends every command still running once the process that started them
//! is gone, however it went.

use std::fs::File;
use std::io::{BufRead, Read};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::OnceLock;
use std::time::Duration;

/// The most of each output stream a bounded command keeps; the rest is read and dropped.
pub const OUTPUT_CAP: usize = 4 << 20;

/// What a bounded shell command left: its exit status (None when it was killed at the limit, by
/// a cancel or by a signal) and what it wrote to each stream, each cut at [`OUTPUT_CAP`] bytes.
pub struct Bounded {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    /// A [`Wake::Cancel`] ended it.
    pub cancelled: bool,
    /// Standard output passed [`OUTPUT_CAP`] and lost its end.
    pub cut: bool,
}

/// What ends a bounded command's wait: its exit, or a caller that no longer wants it.
pub enum Wake {
    Exited,
    Cancel,
}

/// Read a stream to its end on a thread, keeping the first [`OUTPUT_CAP`] bytes; true when it cut.
fn drain(mut from: impl Read + Send + 'static) -> std::thread::JoinHandle<(String, bool)> {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut cut = false;
        let mut buf = [0u8; 8192];
        while let Ok(n) = from.read(&mut buf) {
            if n == 0 {
                break;
            }
            let room = OUTPUT_CAP.saturating_sub(kept.len());
            cut |= n > room;
            kept.extend_from_slice(&buf[..n.min(room)]);
        }
        (String::from_utf8_lossy(&kept).into_owned(), cut)
    })
}

/// Run `sh -c run` in `cwd` for at most `limit`, with `env` added to the environment. `wake` is a
/// channel the caller made: a [`Wake::Cancel`] sent on a clone of its sender ends the command at
/// once. Both streams are read on threads, so a command that fills a pipe cannot block, and the
/// exit is awaited by a thread blocked in `waitid`, so no poll runs. The command's whole process
/// group is killed before the command is reaped, so the group id cannot belong to another process
/// yet, and a background child holding a pipe cannot outlast the command. When [`guard`] started a
/// guard, the group is named to it from the command's own process before `sh` runs, and struck
/// from it before the command is reaped. Git never asks for credentials.
pub fn bounded_with(
    run: &str,
    cwd: &Path,
    env: &[(String, String)],
    limit: Duration,
    wake: (Sender<Wake>, Receiver<Wake>),
) -> Result<Bounded, String> {
    let mut command = Command::new("sh");
    command.arg("-c").arg(run).current_dir(cwd).env("GIT_TERMINAL_PROMPT", "0")
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    if let Some(fd) = GUARD.get().map(|g| g.as_raw_fd()) {
        // SAFETY: runs between fork and exec, after the child has its own group, and only calls
        // signal, getpid and write on the guard's pipe, which exec then closes (it is
        // close-on-exec). A guard that died leaves no reader: SIGPIPE is ignored for the write, so
        // the command still runs, and set back to its default, since exec keeps an ignored signal.
        unsafe {
            command.pre_exec(move || {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                tell(fd, b'+', libc::getpid());
                libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                Ok(())
            })
        };
    }
    let mut child = command.spawn().map_err(|e| format!("sh: {e}"))?;
    let pid = child.id();
    let pgid = pid as i32;
    let out = drain(child.stdout.take().expect("piped"));
    let err = drain(child.stderr.take().expect("piped"));
    let (tx, rx) = wake;
    std::thread::spawn(move || {
        // SAFETY: waitid with WNOWAIT only reports the child's exit and leaves it to be reaped.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        unsafe { libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOWAIT) };
        let _ = tx.send(Wake::Exited);
    });
    let (timed_out, cancelled) = match rx.recv_timeout(limit) {
        Ok(Wake::Exited) => (false, false),
        Ok(Wake::Cancel) => (false, true),
        Err(_) => (true, false),
    };
    // SAFETY: killpg only signals the group the child leads; the child is not reaped yet.
    unsafe { libc::killpg(pgid, libc::SIGKILL) };
    if let Some(fd) = GUARD.get().map(|g| g.as_raw_fd()) {
        tell(fd, b'-', pgid);
    }
    let status = child.wait();
    let code = if timed_out || cancelled { None } else { status.ok().and_then(|s| s.code()) };
    let (stdout, cut) = out.join().unwrap_or_default();
    let (stderr, _) = err.join().unwrap_or_default();
    Ok(Bounded { code, stdout, stderr, timed_out, cancelled, cut })
}

/// The write end of the pipe the guard reads, once [`guard`] started it.
static GUARD: OnceLock<File> = OnceLock::new();

/// Start the guard, `wheel-commands __guard`, for a process that serves bounded commands. Each
/// command runs in its own process group, outside this process's group, so when `wheeld` kills
/// that group, or this process dies any other way, nothing here can end the commands. The guard
/// runs in its own session and reads a pipe only this process writes: it learns each command's
/// group as the command starts and forgets it as the command ends, and once the pipe closes it
/// kills every group it still holds.
pub fn guard() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("the guard's program: {e}"))?;
    let mut guard = Command::new(&exe);
    guard.arg("__guard").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: setsid runs between fork and exec and touches no memory of this process.
    unsafe { guard.pre_exec(|| { libc::setsid(); Ok(()) }) };
    let mut child = guard.spawn().map_err(|e| format!("guard {}: {e}", exe.display()))?;
    let pipe = File::from(OwnedFd::from(child.stdin.take().expect("piped")));
    GUARD.set(pipe).map_err(|_| "the guard is already running".to_string())
}

/// Write `+<group>` or `-<group>` and a newline to the guard's pipe in one `write`, which is
/// atomic at this size. Allocates nothing and takes no lock, so a child may call it before exec.
fn tell(fd: RawFd, sign: u8, group: i32) {
    let mut line = [0u8; 16];
    let mut digits = [0u8; 12];
    let (mut n, mut at) = (group.unsigned_abs(), 0);
    loop {
        digits[at] = b'0' + (n % 10) as u8;
        at += 1;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    line[0] = sign;
    for k in 0..at {
        line[1 + k] = digits[at - 1 - k];
    }
    line[1 + at] = b'\n';
    // SAFETY: writes from a buffer on this stack to a descriptor this process holds open.
    unsafe { libc::write(fd, line.as_ptr().cast(), 2 + at) };
}

/// `wheel-commands __guard`: hold the groups standard input names (`+<group>` adds, `-<group>`
/// removes) until it closes, then kill each group still held.
pub fn hold(from: impl BufRead) {
    let mut groups = std::collections::BTreeSet::new();
    for line in from.lines() {
        let Ok(line) = line else { break };
        let (sign, group) = line.split_at(line.len().min(1));
        match (sign, group.parse::<i32>()) {
            ("+", Ok(g)) if g > 1 => {
                groups.insert(g);
            }
            ("-", Ok(g)) => {
                groups.remove(&g);
            }
            _ => {}
        }
    }
    for g in groups {
        // SAFETY: killpg only signals the group a command of the closed process led.
        unsafe { libc::killpg(g, libc::SIGKILL) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Instant;

    fn bounded(run: &str, cwd: &Path, limit: Duration) -> Result<Bounded, String> {
        bounded_with(run, cwd, &[], limit, channel())
    }

    #[test]
    fn a_bounded_command_ends_at_the_limit_even_when_a_child_holds_the_pipe() {
        let tmp = std::env::temp_dir();
        let b = bounded("sleep 30 & echo up", &tmp, Duration::from_secs(1)).unwrap();
        assert_eq!((b.code, b.stdout.as_str()), (Some(0), "up\n"));
        let b = bounded("sleep 30", &tmp, Duration::from_millis(200)).unwrap();
        assert!(b.timed_out);
    }

    #[test]
    fn a_bounded_command_keeps_output_and_env_and_cuts_at_the_cap() {
        let tmp = std::env::temp_dir();
        let b = bounded("yes | head -c 300000; echo end", &tmp, Duration::from_secs(5)).unwrap();
        assert!(!b.timed_out && b.code == Some(0));
        let b = bounded_with("echo out; echo \"$X\" >&2; exit 3", &tmp, &[("X".into(), "it's \"quoted\"".into())], Duration::from_secs(5), channel()).unwrap();
        assert_eq!((b.code, b.stdout.as_str(), b.stderr.as_str()), (Some(3), "out\n", "it's \"quoted\"\n"));
        let b = bounded(&format!("yes | head -c {}", OUTPUT_CAP + 1000), &tmp, Duration::from_secs(10)).unwrap();
        assert_eq!((b.stdout.len(), b.cut), (OUTPUT_CAP, true));
    }

    #[test]
    fn a_bounded_command_ends_when_cancelled() {
        let tmp = std::env::temp_dir();
        let (tx, rx) = channel();
        let cancel = tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            let _ = cancel.send(Wake::Cancel);
        });
        let t = Instant::now();
        let b = bounded_with("sleep 30", &tmp, &[], Duration::from_secs(20), (tx, rx)).unwrap();
        assert!(b.cancelled && b.code.is_none() && t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    }

    #[test]
    fn the_guard_kills_the_groups_still_held_when_its_pipe_closes() {
        let spawn = |secs: &str| Command::new("sleep").arg(secs).process_group(0).spawn().unwrap();
        let (mut held, mut struck) = (spawn("31451"), spawn("31452"));
        let (r, w) = std::io::pipe().unwrap();
        let w = File::from(OwnedFd::from(w));
        tell(w.as_raw_fd(), b'+', held.id() as i32);
        tell(w.as_raw_fd(), b'+', struck.id() as i32);
        tell(w.as_raw_fd(), b'-', struck.id() as i32);
        drop(w);
        hold(std::io::BufReader::new(r));
        assert_eq!(held.wait().unwrap().code(), None, "the held group is killed");
        assert!(struck.try_wait().unwrap().is_none(), "the struck group runs on");
        struck.kill().unwrap();
        struck.wait().unwrap();
    }

}
