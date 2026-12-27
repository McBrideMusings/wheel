//! The PATH the person's terminals have, as their interactive login shell sets it. launchd starts
//! wheeld with PATH=/usr/bin:/bin:/usr/sbin:/sbin, where neither an agent's program nor most tools
//! a terminal user expects are found. wheeld asks the login shell before anything else runs, and
//! holds the answer as state: every agent lookup, terminal, agent process and refresh command is
//! given it. A shell that ran out of time is asked again every [`RETRY`] until it answers, since a
//! Mac busy at login can make a shell that normally takes a second take more than [`LIMIT`].
//!
//! The shell's startup files are the person's, so they may wait on input or start something that
//! never exits, and an interactive zsh ignores SIGTERM: the shell runs in a session of its own,
//! with no terminal and stdin on /dev/null, and its whole process group is killed with SIGKILL
//! once it has printed PATH, after [`LIMIT`], or when it exits.

use std::io::Read as _;
use std::os::fd::AsRawFd as _;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// How long the shell has to print PATH. The first probe holds up restoring the layout, so a
/// shell that hangs delays it this long; a Mac with hundreds of processes runnable takes seconds,
/// not a second, to start a login shell, and a probe that gives up too soon restores every agent
/// pane with a PATH that has no agent on it.
pub const LIMIT: Duration = Duration::from_secs(20);
/// How long after a shell ran out of time it is asked again.
pub const RETRY: Duration = Duration::from_secs(10);
/// Startup files that print without end never reach PATH; reading stops after this much.
const MOST: usize = 256 * 1024;
/// Brackets PATH in the shell's output, so whatever its startup files print is told apart.
const MARK: u8 = 0x1e;

/// Why a shell gave no PATH, and whether that was running out of time, which asking again can fix.
#[derive(Debug, Clone)]
pub struct Failed {
    pub why: String,
    pub timed_out: bool,
}

/// The shell to ask: `$SHELL`, which launchd sets for an agent from the user's account.
pub fn shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into())
}

/// How busy the Mac is as the probe ends: the one-minute load average beside the core count. A
/// shell that is slow because of what else is starting reads high here; one slow on its own does not.
fn busy() -> String {
    let mut load = [0f64; 1];
    // SAFETY: getloadavg writes at most one f64 into the one-element array it is given.
    let n = unsafe { libc::getloadavg(load.as_mut_ptr(), 1) };
    let cores = std::thread::available_parallelism().map_or(0, |c| c.get());
    match n {
        1 => format!("load {:.1} on {cores} cores", load[0]),
        _ => format!("load unknown on {cores} cores"),
    }
}

/// Ask `shell` for PATH as [`probe`] does, on the `try_`th try, and say how it went as `status`
/// reports it, with `own` (the PATH wheeld was started with) in force when the shell gave none.
/// True when it ran out of time and is worth asking again. It runs before logging starts, so it
/// logs nothing itself: the caller logs what it returns.
pub fn ask(shell: &str, own: &str, try_: u32) -> (wheel_proto::LoginPath, bool) {
    let start = Instant::now();
    let on_try = match try_ {
        1 => String::new(),
        n => format!(" on try {n}"),
    };
    match probe(shell, LIMIT) {
        Ok(path) => {
            let how = format!(
                "{shell} -il gave it in {} ms{on_try}; {}",
                start.elapsed().as_millis(),
                busy()
            );
            (
                wheel_proto::LoginPath {
                    path,
                    how,
                    problem: None,
                },
                false,
            )
        }
        Err(failed) => {
            let again = match failed.timed_out {
                true => format!("; asking again every {} s", RETRY.as_secs()),
                false => String::new(),
            };
            let login_path = wheel_proto::LoginPath {
                path: own.to_string(),
                how: "the PATH wheeld was started with, because the login shell gave none".into(),
                problem: Some(format!(
                    "{} (after {} ms; {}){on_try}{again}",
                    failed.why,
                    start.elapsed().as_millis(),
                    busy()
                )),
            };
            (login_path, failed.timed_out)
        }
    }
}

/// Ask `shell -il` for PATH; blocks for up to `limit`. Why not, when it gave none.
pub fn probe(shell: &str, limit: Duration) -> Result<String, Failed> {
    ask_shell(shell, None, r#"printf '\036%s\036' "$PATH""#, "PATH", 1, limit)
        .map(|mut values| values.remove(0))
}

/// Ask one `shell -il`, started in `cwd`, for the value of each environment variable in `vars`:
/// what a terminal opened there would hold, since the person's startup files may set them per
/// directory. An unset variable answers empty. Blocks for up to `limit`.
pub fn probe_in(shell: &str, cwd: &Path, vars: &[&str], limit: Duration) -> Result<Vec<String>, Failed> {
    let mut script = String::from(r"printf '\036'");
    for var in vars {
        script.push_str(&format!(r#"; printf '%s\036' "${{{var}-}}""#));
    }
    ask_shell(shell, Some(cwd), &script, &vars.join(", "), vars.len(), limit)
}

/// Run `script` in `shell -ilc`, in `cwd` when given, and return the `count` values it printed,
/// each between two [`MARK`]s; `what` names the answer in the errors.
fn ask_shell(
    shell: &str,
    cwd: Option<&Path>,
    script: &str,
    what: &str,
    count: usize,
    limit: Duration,
) -> Result<Vec<String>, Failed> {
    Asking::start(shell, cwd, script)?.answer(what, count, limit)
}

fn failed(why: String) -> Failed {
    Failed {
        why,
        timed_out: false,
    }
}

/// A shell that has been started and not yet waited for.
struct Asking {
    name: String,
    child: Child,
    watch: Option<Watchdog>,
}

impl Asking {
    fn start(shell: &str, cwd: Option<&Path>, script: &str) -> Result<Asking, Failed> {
        let name = Path::new(shell).file_name().and_then(|n| n.to_str()).unwrap_or(shell).to_string();
        let mut command = Command::new(shell);
        command.args(["-ilc", script]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        // SAFETY: setsid is async-signal-safe and touches no memory of this process. A new session
        // makes the shell lead its own group, with no terminal to wait on.
        unsafe {
            command.pre_exec(|| match libc::setsid() {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        let child = command.spawn().map_err(|e| failed(format!("could not start {shell}: {e}")))?;
        let watch = Watchdog::start(child.id() as libc::pid_t);
        Ok(Asking { name, child, watch })
    }

    /// Wait up to `limit` for the `count` values, then stop the shell's group.
    fn answer(self, what: &str, count: usize, limit: Duration) -> Result<Vec<String>, Failed> {
        let Asking { name, mut child, watch } = self;
        let start = Instant::now();
        let pid = child.id() as libc::pid_t;
        let mut out = child.stdout.take().expect("stdout is piped");

        let mut bytes = Vec::new();
        let mut chunk = [0u8; 4096];
        let answer = loop {
            let parts: Vec<&[u8]> = bytes.split(|b| *b == MARK).collect();
            if parts.len() >= count + 2 {
                break Ok(parts[1..=count].iter().map(|p| String::from_utf8_lossy(p).into_owned()).collect());
            }
            if bytes.len() > MOST {
                break Err(failed(format!(
                    "{name} -il printed over 256 KB without {what}, so it was stopped; something in its startup files prints without end"
                )));
            }
            let Some(left) = limit.checked_sub(start.elapsed()).filter(|l| !l.is_zero()) else {
                break Err(Failed {
                    why: format!(
                        "{name} -il did not finish within {} s, so it was stopped; something in its startup files waits for input, or the Mac was too busy",
                        limit.as_secs()
                    ),
                    timed_out: true,
                });
            };
            let mut poller = libc::pollfd {
                fd: out.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let millis = left.as_millis().clamp(1, i32::MAX as u128) as i32;
            // SAFETY: one pollfd, owned by this frame, for a descriptor `out` keeps open.
            let ready = unsafe { libc::poll(&mut poller, 1, millis) };
            if ready < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break Err(failed(format!("wheeld could not wait for {name} -il to print {what}: {e}")));
            }
            if ready == 0 {
                continue;
            }
            match out.read(&mut chunk) {
                Ok(0) => break Err(failed(format!("{name} -il exited without printing {what}"))),
                Ok(n) => bytes.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => break Err(failed(format!("wheeld could not read what {name} -il printed: {e}"))),
            }
        };
        // The shell may be done while something its startup files began is not; the child is not
        // reaped until after the signal, so its pid, and the group's, cannot have been reused.
        // SAFETY: a signal to a process group this function made.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
        let _ = child.wait();
        if let Some(watch) = watch {
            watch.stand_down();
        }
        answer
    }
}

/// A forked process that kills the shell's group if wheeld dies before [`Watchdog::stand_down`]:
/// the shell leads a session of its own, so nothing else takes it down with wheeld.
struct Watchdog {
    pid: libc::pid_t,
    stop: libc::c_int,
}

impl Watchdog {
    /// Fork the watcher of process group `group`; None when a pipe or the fork failed.
    fn start(group: libc::pid_t) -> Option<Watchdog> {
        let mut ends = [0 as libc::c_int; 2];
        // SAFETY: `ends` holds the two descriptors pipe writes.
        if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
            return None;
        }
        let [read, write] = ends;
        // Close-on-exec keeps the write end out of every process wheeld starts later, which
        // would otherwise hold the pipe open past wheeld's death.
        // SAFETY: fcntl on descriptors this function just made.
        unsafe {
            libc::fcntl(read, libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(write, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        // SAFETY: the child calls only close, read, kill and _exit, which are async-signal-safe,
        // as fork in a process with other threads requires.
        match unsafe { libc::fork() } {
            -1 => {
                // SAFETY: closing the descriptors made above.
                unsafe {
                    libc::close(read);
                    libc::close(write);
                }
                None
            }
            0 => unsafe {
                libc::close(write);
                let mut byte = 0u8;
                loop {
                    match libc::read(read, (&mut byte as *mut u8).cast(), 1) {
                        1 => libc::_exit(0),
                        0 => break,
                        _ if std::io::Error::last_os_error().raw_os_error()
                            == Some(libc::EINTR) => {}
                        _ => break,
                    }
                }
                libc::kill(-group, libc::SIGKILL);
                libc::_exit(0)
            },
            pid => {
                // SAFETY: closing the read end the parent does not use.
                unsafe { libc::close(read) };
                Some(Watchdog { pid, stop: write })
            }
        }
    }

    /// The shell's group is already stopped: tell the watcher to leave it alone, and reap it.
    fn stand_down(self) {
        // SAFETY: writes one byte to, then closes, the descriptor this struct owns; waitpid
        // reaps the child this struct forked.
        unsafe {
            libc::write(self.stop, [0u8].as_ptr().cast(), 1);
            libc::close(self.stop);
            let mut status = 0;
            libc::waitpid(self.pid, &mut status, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_that_never_prints_path_is_stopped_with_its_group() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = crate::test_support::scratch();
        let (shell, group, ran_out) = (root.join("shell"), root.join("group"), root.join("ran_out"));
        // The shell writes `$$`, the group it leads, once its background sleep is running. It
        // writes `ran_out` only if it is left to end by itself, a minute on.
        let script = format!(
            "#!/bin/sh\nsleep 600 &\necho $$ > {0}.tmp && mv {0}.tmp {0}\nsleep 60 && : > {1}\n",
            group.display(),
            ran_out.display()
        );
        std::fs::write(&shell, script).unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let asking = Asking::start(&shell.display().to_string(), None, "").unwrap();
        // The limit starts once the shell has run, however long a loaded Mac takes to start it.
        assert!(wait_for(|| read_group(&group).is_some(), true), "the shell never started");
        let group = read_group(&group).unwrap();
        let failed = asking.answer("PATH", 1, Duration::from_millis(500)).unwrap_err();
        assert!(failed.timed_out, "{failed:?}");
        assert!(!ran_out.exists(), "the probe waited for the shell to end by itself");
        assert!(wait_for(|| group_alive(group), false), "the shell's group outlived the probe");
    }

    #[test]
    fn the_shell_is_asked_from_the_directory_the_agent_runs_in() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = crate::test_support::scratch();
        let (routed, plain) = (root.join("routed"), root.join("plain"));
        std::fs::create_dir_all(&routed).unwrap();
        std::fs::create_dir_all(&plain).unwrap();
        // A shell whose startup files set the variable for one directory only, as a per-directory
        // hook in the person's rc file does.
        let shell = root.join("shell");
        std::fs::write(
            &shell,
            "#!/bin/sh\ncase \"$(pwd -P)\" in */routed) export WHEEL_TEST_HOME=/routed/home;; esac\neval \"$2\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let shell = shell.display().to_string();
        let limit = Duration::from_secs(20);
        assert_eq!(
            probe_in(&shell, &routed, &["WHEEL_TEST_HOME", "WHEEL_TEST_UNSET"], limit).unwrap(),
            ["/routed/home", ""]
        );
        assert_eq!(
            probe_in(&shell, &plain, &["WHEEL_TEST_HOME"], limit).unwrap(),
            [""]
        );
    }

    #[test]
    fn a_wheeld_killed_mid_probe_takes_the_shells_group_with_it() {
        if let Ok(shell) = std::env::var("WHEEL_LOGIN_PATH_PROBE_SHELL") {
            let _ = probe(&shell, Duration::from_secs(30));
            return;
        }
        let (shell, group_file) = sleeper_shell("wheel-login-kill");
        let mut probing = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "login_path::tests::a_wheeld_killed_mid_probe_takes_the_shells_group_with_it",
            ])
            .env("WHEEL_LOGIN_PATH_PROBE_SHELL", &shell)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // Under load the shell can take seconds to start, and the watcher seconds to kill its
        // group, so each wait polls up to a deadline that outlasts it.
        assert!(
            wait_for(|| read_group(&group_file).is_some(), true),
            "the shell never started"
        );
        let group = read_group(&group_file).unwrap();
        probing.kill().unwrap();
        probing.wait().unwrap();
        let gone = wait_for(|| group_alive(group), false);
        std::fs::remove_file(&shell).unwrap();
        let _ = std::fs::remove_file(&group_file);
        assert!(gone, "the shell's group outlived wheeld");
    }

    /// A shell that writes its process group to a file beside it, then waits on two sleeps;
    /// the group, not a process-table search, says whether its children are still alive.
    fn sleeper_shell(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir();
        let shell = dir.join(format!("{name}-{}", std::process::id()));
        let group = dir.join(format!("{name}-{}.group", std::process::id()));
        let _ = std::fs::remove_file(&group);
        let script = format!(
            "#!/bin/sh\nps -o pgid= -p $$ | tr -d ' ' > {}.tmp && mv {}.tmp {}\nsleep 600 & sleep 600\n",
            group.display(),
            group.display(),
            group.display()
        );
        std::fs::write(&shell, script).unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        (shell, group)
    }

    fn read_group(file: &std::path::Path) -> Option<i32> {
        std::fs::read_to_string(file).ok()?.trim().parse().ok()
    }

    fn group_alive(group: i32) -> bool {
        // SAFETY: signal 0 only asks whether any process in the group exists.
        unsafe { libc::kill(-group, 0) == 0 }
    }

    /// Poll `check` until it returns `want` or 60s pass; whether it did.
    fn wait_for(check: impl Fn() -> bool, want: bool) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(60) {
            if check() == want {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }
}
