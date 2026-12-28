//! A tailnet node inside this process: libtailscale's C API (tailscale.h) with owned handles.

use std::ffi::{CStr, CString};
use std::io;
use std::os::fd::{AsFd as _, AsRawFd as _, BorrowedFd, FromRawFd as _, IntoRawFd as _, OwnedFd};
use std::os::raw::{c_char, c_int};
use std::path::Path;
use std::time::Duration;

#[allow(non_camel_case_types)]
type tailscale = c_int;

extern "C" {
    fn tailscale_new() -> tailscale;
    fn tailscale_start(sd: tailscale) -> c_int;
    fn tailscale_close(sd: tailscale) -> c_int;
    fn tailscale_set_dir(sd: tailscale, dir: *const c_char) -> c_int;
    fn tailscale_set_hostname(sd: tailscale, hostname: *const c_char) -> c_int;
    fn tailscale_set_control_url(sd: tailscale, url: *const c_char) -> c_int;
    fn tailscale_set_logfd(sd: tailscale, fd: c_int) -> c_int;
    fn tailscale_listen(sd: tailscale, network: *const c_char, addr: *const c_char, out: *mut c_int) -> c_int;
    fn tailscale_accept(listener: c_int, out: *mut c_int) -> c_int;
    fn tailscale_getremoteaddr(listener: c_int, conn: c_int, buf: *mut c_char, len: usize) -> c_int;
    fn tailscale_loopback(sd: tailscale, addr: *mut c_char, len: usize, proxy_cred: *mut c_char, api_cred: *mut c_char) -> c_int;
    fn tailscale_status_json(sd: tailscale, out: *mut *mut c_char) -> c_int;
    fn tailscale_errmsg(sd: tailscale, buf: *mut c_char, len: usize) -> c_int;
    #[cfg(target_os = "macos")]
    fn WheelExec(path: *const c_char, argv: *const *const c_char, envp: *const *const c_char) -> c_int;
}

/// Replace this process with `program`, given `args` (the first is what it is called) and `env` as
/// `NAME=value`. An exec made while Go's runtime is running has to go through Go, which holds its
/// own preemption signals off it (`wheel_exec_darwin.go`). Returns only when the exec failed.
#[cfg(target_os = "macos")]
pub fn exec(program: &[u8], args: &[Vec<u8>], env: &[Vec<u8>]) -> io::Error {
    let strings = |list: &[Vec<u8>]| list.iter().map(|s| CString::new(s.as_slice())).collect::<Result<Vec<_>, _>>();
    let (Ok(program), Ok(args), Ok(env)) = (CString::new(program), strings(args), strings(env)) else {
        return io::Error::new(io::ErrorKind::InvalidInput, "nul byte found in provided data");
    };
    let ends = |list: &[CString]| list.iter().map(|s| s.as_ptr()).chain([std::ptr::null()]).collect::<Vec<_>>();
    let (argv, envp) = (ends(&args), ends(&env));
    // SAFETY: a NUL-terminated program and two null-terminated lists of strings, all alive for the
    // call, which copies what it reads.
    io::Error::from_raw_os_error(unsafe { WheelExec(program.as_ptr(), argv.as_ptr(), envp.as_ptr()) })
}

fn c_string(text: &str) -> io::Result<CString> {
    CString::new(text).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
}

/// The text of a NUL-terminated buffer.
fn text(buf: &[u8]) -> String {
    CStr::from_bytes_until_nul(buf).map_or_else(|_| String::new(), |s| s.to_string_lossy().into_owned())
}

/// How tsnet's local API is reached: an address on loopback and the password it takes.
#[derive(Clone)]
pub struct LocalApi {
    pub address: String,
    pub credential: String,
}

/// One tailnet node. Dropping it takes it off the tailnet; its identity stays in its directory.
pub struct Node(tailscale);

impl Node {
    /// A node keeping its identity in `dir`, joining as `hostname`, writing its log lines to
    /// `log`. `control` is another coordination server than Tailscale's (a check's).
    pub fn new(dir: &Path, hostname: &str, control: Option<&str>, log: OwnedFd) -> io::Result<Node> {
        // SAFETY: takes no arguments; the handle it returns is closed by `drop`.
        let node = Node(unsafe { tailscale_new() });
        let dir = c_string(&dir.to_string_lossy())?;
        let hostname = c_string(hostname)?;
        // SAFETY: `node.0` is open and every string outlives its call, which copies it. The log
        // descriptor is given to the library, which owns it from here.
        unsafe {
            node.check(tailscale_set_logfd(node.0, log.into_raw_fd()))?;
            node.check(tailscale_set_dir(node.0, dir.as_ptr()))?;
            node.check(tailscale_set_hostname(node.0, hostname.as_ptr()))?;
            if let Some(control) = control {
                let control = c_string(control)?;
                node.check(tailscale_set_control_url(node.0, control.as_ptr()))?;
            }
        }
        Ok(node)
    }

    fn check(&self, code: c_int) -> io::Result<()> {
        if code == 0 {
            return Ok(());
        }
        let mut buf = [0u8; 1024];
        // SAFETY: `buf` is writable for the length passed.
        unsafe { tailscale_errmsg(self.0, buf.as_mut_ptr().cast(), buf.len()) };
        Err(io::Error::other(match text(&buf) {
            why if why.is_empty() => format!("libtailscale error {code}"),
            why => why,
        }))
    }

    /// Start connecting. It returns before the node is logged in; `status` says how far it is.
    pub fn start(&self) -> io::Result<()> {
        // SAFETY: the handle is open.
        self.check(unsafe { tailscale_start(self.0) })
    }

    /// The backend's status, as the JSON of Tailscale's `ipnstate.Status`.
    pub fn status(&self) -> io::Result<String> {
        let mut out: *mut c_char = std::ptr::null_mut();
        // SAFETY: `out` receives a malloc'd string this function frees.
        self.check(unsafe { tailscale_status_json(self.0, &mut out) })?;
        if out.is_null() {
            return Err(io::Error::other("libtailscale returned no status"));
        }
        // SAFETY: a non-null result is a NUL-terminated string, freed once, here.
        unsafe {
            let json = CStr::from_ptr(out).to_string_lossy().into_owned();
            libc::free(out.cast());
            Ok(json)
        }
    }

    /// Start (once) tsnet's loopback server and say how its local API is reached.
    pub fn local_api(&self) -> io::Result<LocalApi> {
        let (mut address, mut proxy, mut api) = ([0u8; 128], [0u8; 33], [0u8; 33]);
        // SAFETY: both credential buffers are the 33 bytes the call requires, and `address` is
        // writable for the length passed.
        self.check(unsafe { tailscale_loopback(self.0, address.as_mut_ptr().cast(), address.len(), proxy.as_mut_ptr().cast(), api.as_mut_ptr().cast()) })?;
        Ok(LocalApi { address: text(&address), credential: text(&api) })
    }

    /// Listen on the node's tailnet addresses, for TCP `port`.
    pub fn listen(&self, port: u16) -> io::Result<Listener> {
        let (network, addr) = (c_string("tcp")?, c_string(&format!(":{port}"))?);
        let mut fd: c_int = -1;
        // SAFETY: both strings outlive the call and `fd` receives a descriptor this process owns.
        self.check(unsafe { tailscale_listen(self.0, network.as_ptr(), addr.as_ptr(), &mut fd) })?;
        // SAFETY: a successful listen returns a new descriptor; closing it stops the listener.
        Ok(Listener(unsafe { OwnedFd::from_raw_fd(fd) }))
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        // SAFETY: the handle is closed once, here.
        unsafe { tailscale_close(self.0) };
    }
}

/// A listening socket on the tailnet. Dropping it stops listening.
pub struct Listener(OwnedFd);

impl Listener {
    /// The next connection and the tailnet IP it came from, or None if `wait` passes first. The
    /// connection is one end of a local stream socket carrying the tailnet connection's bytes.
    pub fn accept(&self, wait: Duration) -> io::Result<Option<(OwnedFd, String)>> {
        let mut ready = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one pollfd, for a descriptor this listener owns.
        match unsafe { libc::poll(&mut ready, 1, wait.as_millis() as c_int) } {
            0 => return Ok(None),
            n if n < 0 => {
                let error = io::Error::last_os_error();
                return if error.kind() == io::ErrorKind::Interrupted { Ok(None) } else { Err(error) };
            }
            _ => {}
        }
        let mut conn: c_int = -1;
        // SAFETY: the listener is open and `conn` receives a descriptor this process owns.
        if unsafe { tailscale_accept(self.0.as_raw_fd(), &mut conn) } != 0 {
            return Err(io::Error::other("the tailnet listener closed"));
        }
        // SAFETY: a successful accept returns a new descriptor.
        let conn = unsafe { OwnedFd::from_raw_fd(conn) };
        let from = remote_ip(self.0.as_raw_fd(), conn.as_fd())?;
        Ok(Some((conn, from)))
    }
}

fn remote_ip(listener: c_int, conn: BorrowedFd<'_>) -> io::Result<String> {
    let mut buf = [0u8; 64];
    // SAFETY: both descriptors are open and `buf` is writable for the length passed.
    let code = unsafe { tailscale_getremoteaddr(listener, conn.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
    if code != 0 {
        return Err(io::Error::other(format!("no remote address for a tailnet connection (error {code})")));
    }
    // An IPv6 address comes back in brackets.
    Ok(text(&buf).trim_matches(['[', ']']).to_owned())
}

#[cfg(all(test, target_os = "macos"))]
mod exec_tests {
    /// The test runs itself again: an exec replaces the process that makes it.
    #[test]
    fn an_exec_through_go_hands_over_the_name_arguments_and_environment() {
        if std::env::var_os("WHEEL_TEST_EXEC").is_some() {
            let args = [b"called-this".to_vec(), b"-c".to_vec(), br#"echo "ran $0 $1 $GIVEN""#.to_vec(), b"sh".to_vec(), b"two words".to_vec()];
            panic!("{}", super::exec(b"/bin/sh", &args, &[b"GIVEN=this".to_vec()]));
        }
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "exec_tests::an_exec_through_go_hands_over_the_name_arguments_and_environment", "--nocapture"])
            .env("WHEEL_TEST_EXEC", "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&run.stdout);
        assert!(said.ends_with("ran sh two words this\n"), "{said}{}", String::from_utf8_lossy(&run.stderr));
    }

    #[test]
    fn an_exec_of_nothing_says_why() {
        let error = super::exec(b"/nowhere/wheeld", &[b"wheeld".to_vec()], &[]);
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    }
}
