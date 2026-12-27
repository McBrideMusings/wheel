//! Starting a process that leads a session of its own, without forking wheeld.
//!
//! A fork of a process with other threads copies whatever they hold at that moment: on macOS a
//! first use of libnotify in progress on another thread aborts the child before it execs
//! ("os_once_t is corrupt"), and std still reports the spawn as a success. `posix_spawn` makes the
//! new session in the kernel. [`std::process::Command`] forks too, so it is not used where it
//! would: with `pre_exec`, or with a program that is not an absolute path (see [`resolve`]).

use std::collections::BTreeMap;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::os::fd::RawFd;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

#[cfg(target_os = "macos")]
const SETSID: libc::c_int = 0x0400;
#[cfg(target_os = "linux")]
const SETSID: libc::c_int = libc::POSIX_SPAWN_SETSID as libc::c_int;

/// The argument that starts `wheeld` as [`take_terminal`]: macOS gives a session a controlling
/// terminal only when its leader asks, which posix_spawn cannot do for it.
pub const TTY_ARG: &str = "--take-terminal";

/// Where [`take_terminal`] writes why it could not exec.
const REPORT: RawFd = 3;

/// `wheeld --take-terminal <program> <argv0> [args…]`, a session leader with a terminal on stdin:
/// make it the controlling terminal and exec the program.
pub fn take_terminal() -> ! {
    use std::os::unix::process::CommandExt as _;
    let mut args = std::env::args_os().skip(2);
    let (Some(program), Some(argv0)) = (args.next(), args.next()) else {
        std::process::exit(2);
    };
    // SAFETY: each call takes integers only. Close-on-exec makes the report end at the exec.
    let taken = unsafe {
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

#[cfg(target_os = "linux")]
extern "C" {
    fn posix_spawn_file_actions_addclosefrom_np(actions: *mut libc::posix_spawn_file_actions_t, from: libc::c_int) -> libc::c_int;
}

/// The first executable file `program` names: itself, against `cwd`, when it holds a slash, else
/// the first on `path`, a colon-separated list. Always absolute when `cwd` is.
pub(crate) fn resolve(program: impl AsRef<Path>, path: impl AsRef<OsStr>, cwd: &Path) -> Option<PathBuf> {
    let program = program.as_ref();
    let runs = |p: &PathBuf| p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if program.as_os_str().as_bytes().contains(&b'/') {
        return Some(cwd.join(program)).filter(runs);
    }
    std::env::split_paths(path.as_ref())
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| cwd.join(d).join(program))
        .find(runs)
}

/// What a child's descriptor is. Every descriptor not named is closed in the child.
pub(crate) enum Fd<'a> {
    Null,
    /// A copy of this one of ours, or of one set earlier in the list.
    Copy(RawFd),
    /// This file, opened for reading and writing.
    Open(&'a Path),
}

/// A program to start as the leader of a new session, with wheeld's environment and default
/// signals.
pub(crate) struct Spawn {
    program: PathBuf,
    args: Vec<OsString>,
    env: BTreeMap<OsString, OsString>,
    cwd: Option<PathBuf>,
}

impl Spawn {
    /// `program` is a path, not searched for: see [`resolve`].
    pub(crate) fn new(program: impl Into<PathBuf>) -> Spawn {
        let program = program.into();
        Spawn {
            args: vec![program.clone().into_os_string()],
            program,
            env: std::env::vars_os().collect(),
            cwd: None,
        }
    }

    pub(crate) fn arg0(&mut self, arg: impl Into<OsString>) -> &mut Spawn {
        self.args[0] = arg.into();
        self
    }

    pub(crate) fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Spawn {
        self.args.push(arg.as_ref().to_owned());
        self
    }

    pub(crate) fn args<S: AsRef<OsStr>>(&mut self, args: impl IntoIterator<Item = S>) -> &mut Spawn {
        for arg in args {
            self.arg(arg);
        }
        self
    }

    pub(crate) fn env(&mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Spawn {
        self.env.insert(key.as_ref().to_owned(), value.as_ref().to_owned());
        self
    }

    pub(crate) fn env_remove(&mut self, key: impl AsRef<OsStr>) -> &mut Spawn {
        self.env.remove(key.as_ref());
        self
    }

    pub(crate) fn get_env(&self, key: impl AsRef<OsStr>) -> Option<&OsStr> {
        self.env.get(key.as_ref()).map(OsString::as_os_str)
    }

    pub(crate) fn current_dir(&mut self, dir: impl Into<PathBuf>) -> &mut Spawn {
        self.cwd = Some(dir.into());
        self
    }

    /// Start it with `tty` as its controlling terminal, stdin, stdout and stderr. `helper` is
    /// `wheeld`, which [`take_terminal`]s on macOS.
    #[cfg(target_os = "linux")]
    pub(crate) fn spawn_on(&self, tty: &Path, _helper: &Path) -> std::io::Result<Child> {
        // A session leader that opens a terminal takes it as its controlling one.
        self.spawn(&[(0, Fd::Open(tty)), (1, Fd::Copy(0)), (2, Fd::Copy(0))])
    }

    /// Start it with `tty` as its controlling terminal, stdin, stdout and stderr. `helper` is
    /// `wheeld`, which [`take_terminal`]s on macOS.
    #[cfg(target_os = "macos")]
    pub(crate) fn spawn_on(&self, tty: &Path, helper: &Path) -> std::io::Result<Child> {
        use std::io::Read as _;
        use std::os::fd::AsRawFd as _;
        let mut through = Spawn {
            program: helper.to_owned(),
            args: vec![helper.into(), TTY_ARG.into(), self.program.clone().into()],
            env: self.env.clone(),
            cwd: self.cwd.clone(),
        };
        through.args(&self.args);
        let (mut report, theirs) = std::io::pipe()?;
        let mut child = through.spawn(&[(0, Fd::Open(tty)), (1, Fd::Copy(0)), (2, Fd::Copy(0)), (REPORT, Fd::Copy(theirs.as_raw_fd()))])?;
        drop(theirs);
        let mut why = Vec::new();
        report.read_to_end(&mut why)?;
        match <[u8; 4]>::try_from(why.as_slice()) {
            Ok(code) => {
                let _ = child.wait();
                Err(std::io::Error::from_raw_os_error(i32::from_ne_bytes(code)))
            }
            Err(_) => Ok(child),
        }
    }

    /// Start it with `fds`, each a number in the child and what it is there.
    pub(crate) fn spawn(&self, fds: &[(RawFd, Fd<'_>)]) -> std::io::Result<Child> {
        let program = c_string(self.program.as_os_str())?;
        let args = self.args.iter().map(|a| c_string(a)).collect::<std::io::Result<Vec<_>>>()?;
        let env = self
            .env
            .iter()
            .map(|(k, v)| {
                let mut entry = k.clone().into_vec();
                entry.push(b'=');
                entry.extend_from_slice(v.as_bytes());
                c_string(OsStr::from_bytes(&entry))
            })
            .collect::<std::io::Result<Vec<_>>>()?;
        let cwd = self.cwd.as_ref().map(|d| c_string(d.as_os_str())).transpose()?;
        let opened = fds
            .iter()
            .filter_map(|(_, fd)| match fd {
                Fd::Null => Some(Ok(c"/dev/null".to_owned())),
                Fd::Open(path) => Some(c_string(path.as_os_str())),
                Fd::Copy(_) => None,
            })
            .collect::<std::io::Result<Vec<_>>>()?;

        let mut actions = Actions::new()?;
        let mut attributes = Attributes::new()?;
        let mut opened = opened.iter();
        // SAFETY: both objects are initialised, and every string outlives the posix_spawn below.
        unsafe {
            if let Some(cwd) = &cwd {
                check(libc::posix_spawn_file_actions_addchdir_np(&mut actions.0, cwd.as_ptr()))?;
            }
            for (at, fd) in fds {
                check(match fd {
                    Fd::Copy(ours) => libc::posix_spawn_file_actions_adddup2(&mut actions.0, *ours, *at),
                    Fd::Null | Fd::Open(_) => {
                        let path: &CStr = opened.next().expect("one path for each");
                        libc::posix_spawn_file_actions_addopen(&mut actions.0, *at, path.as_ptr(), libc::O_RDWR, 0)
                    }
                })?;
            }
            #[allow(unused_mut)]
            let mut flags = SETSID | libc::POSIX_SPAWN_SETSIGDEF as libc::c_int | libc::POSIX_SPAWN_SETSIGMASK as libc::c_int;
            #[cfg(target_os = "macos")]
            {
                flags |= libc::POSIX_SPAWN_CLOEXEC_DEFAULT;
            }
            #[cfg(target_os = "linux")]
            {
                let above = fds.iter().map(|(at, _)| at + 1).max().unwrap_or(0);
                check(posix_spawn_file_actions_addclosefrom_np(&mut actions.0, above))?;
            }
            let mut signals: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut signals);
            check(libc::posix_spawnattr_setsigmask(&mut attributes.0, &signals))?;
            // The ones wheeld may ignore, which would otherwise stay ignored past the exec.
            for signal in [libc::SIGPIPE, libc::SIGCHLD, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGALRM] {
                libc::sigaddset(&mut signals, signal);
            }
            check(libc::posix_spawnattr_setsigdefault(&mut attributes.0, &signals))?;
            check(libc::posix_spawnattr_setflags(&mut attributes.0, flags as libc::c_short))?;

            let mut argv: Vec<*mut libc::c_char> = args.iter().map(|a| a.as_ptr().cast_mut()).collect();
            argv.push(std::ptr::null_mut());
            let mut envp: Vec<*mut libc::c_char> = env.iter().map(|e| e.as_ptr().cast_mut()).collect();
            envp.push(std::ptr::null_mut());
            let mut pid = 0;
            check(libc::posix_spawn(&mut pid, program.as_ptr(), &actions.0, &attributes.0, argv.as_ptr(), envp.as_ptr()))?;
            Ok(Child { pid })
        }
    }
}

fn c_string(s: &OsStr) -> std::io::Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "nul byte found in provided data"))
}

/// The posix_spawn calls return their error rather than setting errno.
fn check(rc: libc::c_int) -> std::io::Result<()> {
    match rc {
        0 => Ok(()),
        e => Err(std::io::Error::from_raw_os_error(e)),
    }
}

struct Actions(libc::posix_spawn_file_actions_t);

impl Actions {
    fn new() -> std::io::Result<Actions> {
        // SAFETY: init writes the zeroed object it is given.
        unsafe {
            let mut actions = std::mem::zeroed();
            check(libc::posix_spawn_file_actions_init(&mut actions))?;
            Ok(Actions(actions))
        }
    }
}

impl Drop for Actions {
    fn drop(&mut self) {
        // SAFETY: initialised by `new`, destroyed once.
        unsafe { libc::posix_spawn_file_actions_destroy(&mut self.0) };
    }
}

struct Attributes(libc::posix_spawnattr_t);

impl Attributes {
    fn new() -> std::io::Result<Attributes> {
        // SAFETY: init writes the zeroed object it is given.
        unsafe {
            let mut attributes = std::mem::zeroed();
            check(libc::posix_spawnattr_init(&mut attributes))?;
            Ok(Attributes(attributes))
        }
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: initialised by `new`, destroyed once.
        unsafe { libc::posix_spawnattr_destroy(&mut self.0) };
    }
}

/// A started process that has not been waited for.
#[derive(Debug)]
pub(crate) struct Child {
    pid: libc::pid_t,
}

impl Child {
    pub(crate) fn id(&self) -> u32 {
        self.pid as u32
    }

    /// Wait for it to end and reap it.
    pub(crate) fn wait(&mut self) -> std::io::Result<ExitStatus> {
        let mut status = 0;
        loop {
            // SAFETY: waitpid writes the one status it is given.
            if unsafe { libc::waitpid(self.pid, &mut status, 0) } == self.pid {
                return Ok(ExitStatus::from_raw(status));
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::os::fd::AsRawFd as _;

    #[test]
    fn a_child_leads_its_own_session_with_no_terminal_and_only_the_descriptors_named() {
        let (mut out, theirs) = std::io::pipe().unwrap();
        // Inherited without the close-on-exec flag, as std never leaves one.
        // SAFETY: dup returns a new descriptor, closed below.
        let stray = unsafe { libc::dup(theirs.as_raw_fd()) };
        let script = format!("(: </dev/tty) 2>/dev/null && echo tty; (: >&{stray}) 2>/dev/null && echo stray; echo ran; exec sleep 30");
        let mut child = Spawn::new("/bin/sh")
            .args(["-c", &script])
            .spawn(&[(0, Fd::Null), (1, Fd::Copy(theirs.as_raw_fd())), (2, Fd::Null)])
            .unwrap();
        drop(theirs);
        // SAFETY: the descriptor made above.
        unsafe { libc::close(stray) };
        let mut said = [0; 4];
        out.read_exact(&mut said).unwrap();
        assert_eq!(&said, b"ran\n");
        // SAFETY: getsid takes a pid and touches no memory of ours.
        assert_eq!(unsafe { libc::getsid(child.pid) }, child.pid);
        crate::procs::kill_group(child.pid);
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
    }

    // macOS needs `wheeld` as the helper: the integration tests' job control covers it there.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_that_never_opens_the_terminal_still_holds_it() {
        let pair = portable_pty::native_pty_system().openpty(portable_pty::PtySize::default()).unwrap();
        let tty = pair.master.tty_name().unwrap();
        let mut child = Spawn::new("/bin/sleep").arg("30").spawn_on(&tty, Path::new("")).unwrap();
        let foreground = pair.master.process_group_leader();
        crate::procs::kill_group(child.pid);
        child.wait().unwrap();
        assert_eq!(foreground, Some(child.pid));
    }

    #[test]
    fn a_program_is_found_on_the_path_or_against_the_directory() {
        assert_eq!(resolve("sh", "/nowhere:/bin", Path::new("/")), Some("/bin/sh".into()));
        assert_eq!(resolve("./sh", "", Path::new("/bin")), Some("/bin/./sh".into()));
        assert_eq!(resolve("sh", "/nowhere", Path::new("/")), None);
    }
}
