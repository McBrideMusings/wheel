//! `wheel-commands` as a program: the guard it starts ends its commands when it is killed, and it
//! still runs commands after its guard died.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A scratch folder for one test, removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("wheel-commands-it-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Scratch(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn poll(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out: {what}");
}

fn alive(needle: &str) -> bool {
    Command::new("pgrep").args(["-f", needle]).stdout(Stdio::null()).status().unwrap().success()
}

/// End leftovers of an earlier failed run of this test, by pid.
fn kill_all(needle: &str) {
    let out = Command::new("pgrep").args(["-f", needle]).output().unwrap();
    for pid in String::from_utf8_lossy(&out.stdout).split_whitespace().filter_map(|p| p.parse::<i32>().ok()) {
        // SAFETY: signalling a pid pgrep just listed.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
}

/// Send one Content-Length framed JSON-RPC message.
fn frame(to: &mut impl std::io::Write, body: &str) {
    write!(to, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    to.flush().unwrap();
}

/// Read one Content-Length framed message.
fn read_frame(from: &mut impl std::io::BufRead) -> String {
    let mut len = 0;
    loop {
        let mut line = String::new();
        assert!(from.read_line(&mut line).unwrap() > 0, "the backend closed its output");
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(n) = line.strip_prefix("Content-Length: ") {
            len = n.parse().unwrap();
        }
    }
    let mut body = vec![0; len];
    from.read_exact(&mut body).unwrap();
    String::from_utf8(body).unwrap()
}

#[test]
fn a_command_backend_killed_with_its_group_takes_its_running_commands_with_it() {
    let p = Scratch::new("guard");
    let pkg = p.0.join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("wheel-plugin.toml"), "[plugin]\nid = \"guardtest\"\nversion = \"0.1.0\"\n\n[commands.actions.stuck]\nrun = \"sleep 31447\"\ntimeout = 600\n").unwrap();
    kill_all("sleep 31447");
    // wheeld starts a backend as its own process group and kills that group when it gives up on it.
    let mut backend = Command::new(env!("CARGO_BIN_EXE_wheel-commands"))
       .current_dir(&pkg).process_group(0)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut to = backend.stdin.take().unwrap();
    frame(&mut to, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    frame(&mut to, r#"{"jsonrpc":"2.0","id":2,"method":"action/invoke","params":{"action":"stuck","args":{}}}"#);
    poll("the action's command starts", || alive("sleep 31447"));
    // SAFETY: killing the group of the backend this test started.
    unsafe { libc::killpg(backend.id() as i32, libc::SIGKILL) };
    backend.wait().unwrap();
    poll("the guard ends the command", || !alive("sleep 31447"));
}

#[test]
fn a_command_backend_whose_guard_died_still_runs_commands() {
    let p = Scratch::new("guard-dead");
    let pkg = p.0.join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("wheel-plugin.toml"), "[plugin]\nid = \"guarddead\"\nversion = \"0.1.0\"\n\n[commands.actions.hello]\nrun = \"echo hi\"\n").unwrap();
    let mut backend = Command::new(env!("CARGO_BIN_EXE_wheel-commands"))
       .current_dir(&pkg)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut to = backend.stdin.take().unwrap();
    let mut from = std::io::BufReader::new(backend.stdout.take().unwrap());
    frame(&mut to, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    read_frame(&mut from);
    let out = Command::new("pgrep").args(["-P", &backend.id().to_string(), "-f", "__guard"]).output().unwrap();
    let guard: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().expect("the backend's guard");
    // SAFETY: killing the guard of the backend this test started.
    unsafe { libc::kill(guard, libc::SIGKILL) };
    // The backend never waits for its guard, so a killed one stays a zombie until the backend exits.
    poll("the guard is dead", || {
        let ps = Command::new("ps").args(["-o", "stat=", "-p", &guard.to_string()]).output().unwrap();
        String::from_utf8_lossy(&ps.stdout).trim().chars().next().is_none_or(|c| c == 'Z')
    });
    frame(&mut to, r#"{"jsonrpc":"2.0","id":2,"method":"action/invoke","params":{"action":"hello","args":{}}}"#);
    let answer = std::iter::repeat_with(|| read_frame(&mut from)).find(|m| m.contains(r#""id":2"#)).unwrap();
    assert!(answer.contains(r#""code":0"#) && answer.contains(r#""stdout":"hi\n""#), "{answer}");
    backend.kill().unwrap();
    backend.wait().unwrap();
}
