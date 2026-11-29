//! A title button's `state` command dies with wheeld: one still running when wheeld is killed is
//! killed by its warden rather than left orphaned.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A scratch directory removed when the test ends, failed or not.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Kills wheeld when dropped, so a test that fails part-way leaves no daemon running.
struct Daemon(std::process::Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// True while `pid` is a process that has not exited (a zombie counts as exited).
fn running(pid: &str) -> bool {
    let out = Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    !stat.trim().is_empty() && !stat.trim_start().starts_with('Z')
}

#[test]
fn a_state_command_in_flight_dies_with_wheeld() {
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-title-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let pid_file = dir.0.join("sleep.pid");
    // The state command backgrounds a long sleep, records its pid, and waits on it.
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!(
            "[[title.button]]\nid = 'slow'\nicon = 'clock'\nstate = 'sleep 47 & echo $! > {}; wait'\nevery = 1\n",
            pid_file.display()
        ),
    )
    .unwrap();
    let saved = serde_json::json!({
        "spaces": [{
            "id": "s1", "name": "project", "cwd": project, "focus": "p1",
            "root": {"node": "pane", "id": "p1", "kind": "web", "scope": "machine", "name": "viewer"},
        }],
        "next_id": 2,
    });
    std::fs::write(dir.0.join("spaces.json"), saved.to_string()).unwrap();
    let mut daemon = Daemon(Command::new(env!("CARGO_BIN_EXE_wheeld"))
        .args(["--listen", "127.0.0.1:0"])
        .arg("--log-dir")
        .arg(&dir.0)
        .arg("--support-dir")
        .arg(&dir.0)
        .arg("--machine-file")
        .arg(dir.0.join("wheel.toml"))
        .stderr(Stdio::null())
        .spawn()
        .unwrap());

    let started = Instant::now();
    let sleep = loop {
        if let Some(pid) = std::fs::read_to_string(&pid_file).ok().filter(|p| !p.trim().is_empty()) {
            break pid.trim().to_string();
        }
        if started.elapsed() > Duration::from_secs(60) {
            panic!("the state command never ran");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(running(&sleep));

    daemon.0.kill().unwrap();
    daemon.0.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while running(&sleep) {
        if Instant::now() > deadline {
            let _ = Command::new("kill").args(["-9", &sleep]).status();
            panic!("sleep {sleep} outlived wheeld");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
