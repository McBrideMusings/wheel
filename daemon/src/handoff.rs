//! A planned restart that keeps every terminal running (ADR-0063): on SIGUSR1 wheeld freezes each
//! terminal ([`crate::pty::Term::freeze`]), writes what the next wheeld needs to `handoff.json` in
//! its support directory, and re-executes the program launchd started it as, which the restart has
//! pointed at the new version. `execve` keeps the pid, so every shell stays this process's child
//! and launchd keeps the job; the PTY masters stay open across it. The new wheeld reads the file
//! once, deletes it, and takes the terminals over as it restores the layout. A crash or a kill
//! never writes the file, and those restarts reopen each shell as before (`resume.rs`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::pty::Frozen;

/// The environment variable naming the handoff file; the new wheeld removes it at once, so no
/// shell or agent inherits it.
pub const ENV: &str = "WHEEL_HANDOFF";

/// The format of `terms` in the file. A wheeld that reads another version takes none of them and
/// hangs up every shell `held` names, so the layout's restore reopens them.
pub const VERSION: u32 = 1;

/// The file as every version writes it: `version` and `held` keep this shape whatever `terms`
/// becomes, so any wheeld can end the shells a handoff it cannot read holds open.
#[derive(serde::Serialize, serde::Deserialize)]
struct Envelope {
    version: u32,
    /// Every PTY master left open across the exec, and its shell.
    held: Vec<HeldFd>,
    /// Children of the old wheeld that are not shells and outlive it by design (a page run's
    /// worker, in its own process group): the new wheeld only reaps them.
    #[serde(default)]
    reap: Vec<u32>,
    #[serde(default)]
    terms: serde_json::Value,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct HeldFd {
    fd: i32,
    pid: Option<u32>,
}

/// One terminal in the handoff.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Carried {
    pub owner: crate::server::Owner,
    pub term: Frozen,
}

/// What the next wheeld runs: the program and arguments this one was started with, and the PTY
/// masters it keeps open.
pub struct Exec {
    program: PathBuf,
    args: Vec<std::ffi::OsString>,
    handoff: PathBuf,
    fds: Vec<i32>,
}

/// Take the handoff file's path out of the environment and mark every PTY master it holds
/// close-on-exec again, so no program this wheeld starts before the layout's restore takes the
/// terminals over inherits one (one that did would keep a closed pane's shell from its hangup).
/// Call before any thread starts. Logs nothing: the log is not open yet.
pub fn take_env() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os(ENV)?);
    std::env::remove_var(ENV);
    #[derive(serde::Deserialize)]
    struct Held {
        held: Vec<HeldFd>,
    }
    // A file that names none: every terminal fd above stderr came over the exec.
    let fds: Vec<i32> = match std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Held>(&b).ok()) {
        Some(held) => held.held.into_iter().map(|h| h.fd).filter(|fd| is_tty(*fd)).collect(),
        None => (3..1024).filter(|fd| is_tty(*fd)).collect(),
    };
    for &fd in &fds {
        let _ = crate::pty::cloexec(fd, true);
    }
    // Nothing has started yet, so every child is one the exec handed over.
    *INHERITED.lock().unwrap_or_else(|e| e.into_inner()) = (fds, children());
    Some(path)
}

/// The PTY masters and children `take_env` found, hung up and reaped when the handoff naming them
/// cannot be read.
static INHERITED: std::sync::Mutex<(Vec<i32>, Vec<u32>)> = std::sync::Mutex::new((Vec::new(), Vec::new()));

/// Hang up every PTY master the exec handed over and reap every child it handed over: what a
/// handoff that cannot be read leaves, since it names neither the shells nor the workers.
fn hang_up_inherited() {
    let (fds, pids) = std::mem::take(&mut *INHERITED.lock().unwrap_or_else(|e| e.into_inner()));
    tracing::error!(shells = fds.len(), children = pids.len(), "the handoff's shells are hung up");
    for fd in fds {
        hang_up(fd, None);
    }
    reap_later(pids.into_iter().filter(|pid| our_child(*pid)).collect());
}

/// Whether `fd` is open and a terminal device, as every PTY master the handoff names is.
fn is_tty(fd: i32) -> bool {
    fd > 2 && unsafe { libc::isatty(fd) } == 1
}

/// Whether `pid` is this process's child and has not been reaped. A child that has exited is
/// reaped here.
fn our_child(pid: u32) -> bool {
    let mut status = 0;
    unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) == 0 }
}

/// Delete a handoff that no exec handed this wheeld: one a failed exec or a crash before the read
/// left behind. It holds every terminal's scrollback.
pub fn remove_stale(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => tracing::warn!(path = %path.display(), "removed a handoff file no re-exec handed this wheeld"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!(path = %path.display(), error = %e, "could not remove a stale handoff file"),
    }
}

/// Where this instance writes its handoff.
pub fn path(support: &Path) -> PathBuf {
    support.join("handoff.json")
}

/// Write the handoff for `terms`, and the other children to reap, to `path`.
fn write(path: &Path, terms: &[Carried], reap: Vec<u32>) -> anyhow::Result<()> {
    let held = terms
        .iter()
        .map(|c| HeldFd { fd: c.term.fd, pid: c.term.pid })
        .collect();
    let envelope = Envelope {
        version: VERSION,
        held,
        reap,
        terms: serde_json::to_value(terms)?,
    };
    // Owner-only: it holds every terminal's scrollback.
    crate::private_file::write(path, &serde_json::to_vec(&envelope)?)?;
    Ok(())
}

/// Read and delete the handoff at `path`. A file this wheeld cannot use gives no terminals: every
/// shell it holds is hung up, its PTY closed and its exit reaped, and the layout's restore opens
/// the panes' shells anew. Never fails; what went wrong is logged.
pub(crate) fn read(path: &Path) -> Vec<Carried> {
    let bytes = std::fs::read(path);
    if let Err(e) = std::fs::remove_file(path) {
        tracing::warn!(path = %path.display(), error = %e, "could not delete the handoff file");
    }
    let bytes = match bytes {
        Ok(bytes) => bytes,
        Err(e) => {
            tracing::error!(path = %path.display(), error = %e, "the handoff file is unreadable; terminal panes reopen their shells");
            hang_up_inherited();
            return Vec::new();
        }
    };
    let envelope: Envelope = match serde_json::from_slice(&bytes) {
        Ok(envelope) => envelope,
        Err(e) => {
            tracing::error!(path = %path.display(), error = %e, "the handoff file is not a handoff; terminal panes reopen their shells");
            hang_up_inherited();
            return Vec::new();
        }
    };
    // Still children that outlive a restart, so the next one leaves them running too.
    for pid in &envelope.reap {
        outlives_restart(*pid);
    }
    reap_later(envelope.reap.clone());
    let terms = if envelope.version != VERSION {
        Err(format!("version {}, this wheeld reads {VERSION}", envelope.version))
    } else {
        serde_json::from_value::<Vec<Carried>>(envelope.terms).map_err(|e| e.to_string())
    };
    match terms {
        Ok(terms) => {
            tracing::info!(version = envelope.version, terms = terms.len(), reap = envelope.reap.len(), "handoff read");
            terms
        }
        Err(why) => {
            tracing::error!(%why, shells = envelope.held.len(), "handoff unusable; its shells are hung up and terminal panes reopen theirs");
            for held in envelope.held {
                hang_up(held.fd, held.pid);
            }
            Vec::new()
        }
    }
}

/// End a shell the handoff held that this wheeld does not take: close its PTY, hang it up and
/// reap its exit. A pid that is not a live child of this process (a shell that had already
/// exited and been reaped) is left alone: it may name another program now.
pub(crate) fn hang_up(fd: i32, pid: Option<u32>) {
    if is_tty(fd) {
        unsafe { libc::close(fd) };
    }
    if let Some(pid) = pid.filter(|pid| our_child(*pid)) {
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGHUP) };
        reap_later(vec![pid]);
    }
}

/// Wait for each of these children on its own thread, so none stays a zombie.
fn reap_later(pids: Vec<u32>) {
    for pid in pids {
        let _ = std::thread::Builder::new()
            .name(format!("reap-{pid}"))
            .spawn(move || {
                crate::pty::wait_pid(pid);
                ended(pid);
            });
    }
}

/// Children started to outlive wheeld (a page run's worker): a re-exec leaves them running and
/// the next wheeld reaps them.
static OUTLIVE: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// Mark child `pid` as one a restart leaves running.
pub(crate) fn outlives_restart(pid: u32) {
    OUTLIVE.lock().unwrap().push(pid);
}

/// Child `pid` has ended; forget it.
pub(crate) fn ended(pid: u32) {
    OUTLIVE.lock().unwrap().retain(|p| *p != pid);
}

/// End this wheeld's children before the exec, as stopping it would: neither `kill_on_drop` nor a
/// refresh warden's watch for wheeld's exit runs across an exec. Each child gets SIGTERM, to its
/// whole process group when it leads one (a refresh's warden, a stream, a hook), then SIGKILL
/// after a second, and is reaped. The shells in `keep` and the children marked
/// [`outlives_restart`] go on; the latter are returned for the next wheeld to reap. Blocking.
fn end_children(keep: &HashSet<u32>) -> Vec<u32> {
    let outlive_marked = OUTLIVE.lock().unwrap().clone();
    let (mut ending, mut outlive) = (Vec::new(), Vec::new());
    let signal = |pid: u32, sig: libc::c_int| unsafe {
        let pid = pid as libc::pid_t;
        if libc::getpgid(pid) == pid {
            if sig == libc::SIGKILL {
                crate::procs::kill_group(pid);
            } else {
                libc::killpg(pid, sig);
            }
        } else {
            libc::kill(pid, sig);
        }
    };
    for pid in children().into_iter().filter(|pid| !keep.contains(pid)) {
        if outlive_marked.contains(&pid) {
            outlive.push(pid);
        } else {
            signal(pid, libc::SIGTERM);
            ending.push(pid);
        }
    }
    let count = ending.len();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while !ending.is_empty() && std::time::Instant::now() < deadline {
        ending.retain(|pid| our_child(*pid));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    for pid in &ending {
        signal(*pid, libc::SIGKILL);
        crate::pty::wait_pid(*pid);
    }
    tracing::info!(ended = count, killed = ending.len(), ?outlive, "children ended before the re-exec");
    outlive
}

/// This process's children.
fn children() -> Vec<u32> {
    children_of(std::process::id())
}

/// `parent`'s children.
#[cfg(target_os = "macos")]
pub(crate) fn children_of(parent: u32) -> Vec<u32> {
    let mut pids = vec![0 as libc::pid_t; 4096];
    let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: proc_listchildpids writes at most `bytes` bytes into `pids`, which this frame owns.
    let n = unsafe { libc::proc_listchildpids(parent as libc::pid_t, pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(usize::try_from(n).unwrap_or(0));
    pids.into_iter().filter(|p| *p > 0).map(|p| p as u32).collect()
}

/// `parent`'s children: every process whose parent field in `/proc/<pid>/stat` is it.
#[cfg(not(target_os = "macos"))]
pub(crate) fn children_of(parent: u32) -> Vec<u32> {
    let me = parent.to_string();
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .and_then(|stat| stat.rsplit_once(')').map(|(_, rest)| rest.split_whitespace().nth(1) == Some(me.as_str())))
                .unwrap_or(false)
        })
        .collect()
}

/// Everything a restart that keeps the terminals does before the exec, once wheeld has stopped
/// serving and saved the layout: freeze every terminal, end the other children, and write the
/// handoff. Blocking.
pub fn prepare(state: &crate::AppState, support: &Path) -> anyhow::Result<Exec> {
    let path = path(support);
    let carried = state.freeze_terms();
    let shells = carried.iter().filter_map(|c| c.term.pid).collect();
    let reap = end_children(&shells);
    write(&path, &carried, reap)?;
    let exec = Exec::new(path.clone(), carried.iter().map(|c| c.term.fd).collect())?;
    tracing::info!(program = %exec.program.display(), terms = carried.len(), handoff = %path.display(), "re-exec");
    Ok(exec)
}

impl Exec {
    /// The program launchd started this wheeld as, so the restart's new `Current` runs: `argv[0]`
    /// when it is absolute, else this executable.
    pub(crate) fn new(handoff: PathBuf, fds: Vec<i32>) -> std::io::Result<Exec> {
        let mut args: Vec<std::ffi::OsString> = std::env::args_os().collect();
        let program = match args.first().map(PathBuf::from) {
            Some(path) if path.is_absolute() => path,
            _ => std::env::current_exe()?,
        };
        if args.is_empty() {
            args.push(program.clone().into_os_string());
        }
        Ok(Exec { program, args, handoff, fds })
    }

    /// The program the exec runs.
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Replace this process with the next wheeld, keeping the PTY masters open across it.
    /// SIGUSR1 is ignored first, so a second restart asked before the next wheeld listens for it
    /// is dropped rather than ending the process and every terminal with it; an ignored signal
    /// stays ignored across the exec until the next wheeld takes it. Returns only when the exec
    /// failed, after deleting the handoff.
    pub fn run(self) -> std::io::Error {
        unsafe { libc::signal(libc::SIGUSR1, libc::SIG_IGN) };
        for fd in &self.fds {
            let _ = crate::pty::cloexec(*fd, false);
        }
        let e = self.exec();
        let _ = std::fs::remove_file(&self.handoff);
        e
    }

    /// Through Go's runtime on macOS: an exec made around it can kill the next wheeld
    /// (`wheel_tailnet::exec`).
    #[cfg(target_os = "macos")]
    fn exec(&self) -> std::io::Error {
        use std::os::unix::ffi::OsStrExt as _;
        let args: Vec<Vec<u8>> = self.args.iter().map(|a| a.as_bytes().to_vec()).collect();
        let env: Vec<Vec<u8>> = std::env::vars_os()
            .filter(|(name, _)| name != ENV)
            .chain([(ENV.into(), self.handoff.clone().into_os_string())])
            .map(|(name, value)| [name.as_bytes(), b"=", value.as_bytes()].concat())
            .collect();
        wheel_tailnet::exec(self.program.as_os_str().as_bytes(), &args, &env)
    }

    #[cfg(not(target_os = "macos"))]
    fn exec(&self) -> std::io::Error {
        use std::os::unix::process::CommandExt;
        std::process::Command::new(&self.program)
            .arg0(&self.args[0])
            .args(&self.args[1..])
            .env(ENV, &self.handoff)
            .exec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A handoff of another version takes no terminal and ends the shell it holds.
    #[test]
    fn another_version_hangs_up_what_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let path = path(dir.path());
        let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        let pair = portable_pty::native_pty_system()
            .openpty(portable_pty::PtySize::default())
            .unwrap();
        let fd = pair.master.as_raw_fd().unwrap();
        let file_at = |fd| {
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            (unsafe { libc::fstat(fd, &mut st) } == 0).then_some((st.st_dev, st.st_ino))
        };
        let held = file_at(fd);
        // The handoff owns the fd now, as after an exec.
        std::mem::forget(pair);
        let envelope = serde_json::json!({
            "version": VERSION + 1,
            "held": [{"fd": fd, "pid": pid}],
            "terms": {"something": "new"},
        });
        std::fs::write(&path, envelope.to_string()).unwrap();
        assert!(read(&path).is_empty());
        assert!(!path.exists(), "read deletes the file");
        // Another test in this process may open a file that takes the closed number at once.
        assert_ne!(file_at(fd), held, "the held fd is closed");
        // reap_later's thread waits for it; std's wait then finds no child, or the status.
        // Until the shell is hung up and reaped.
        while unsafe { libc::kill(pid as libc::pid_t, 0) } == 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = child.try_wait();
    }

    /// A worker the last wheeld left running is still one the next restart leaves running, until
    /// it ends.
    #[test]
    fn a_carried_worker_still_outlives_the_next_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = path(dir.path());
        let mut worker = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = worker.id();
        let envelope = serde_json::json!({"version": VERSION, "held": [], "reap": [pid], "terms": []});
        std::fs::write(&path, envelope.to_string()).unwrap();
        assert!(read(&path).is_empty());
        assert!(OUTLIVE.lock().unwrap().contains(&pid));
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        // Until it is reaped and forgotten.
        while OUTLIVE.lock().unwrap().contains(&pid) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = worker.try_wait();
    }

    /// A file that is not a handoff gives no terminals and no error.
    #[test]
    fn garbage_gives_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = path(dir.path());
        std::fs::write(&path, b"not json").unwrap();
        assert!(read(&path).is_empty());
        assert!(read(&dir.path().join("missing.json")).is_empty());
    }
}
