//! What holds a terminal's foreground, reduced to names a client can pick a tile from: the
//! executable, the first argument and the script a shell or an interpreter runs. No other
//! argument leaves here, so a token on a command line (`curl -H 'Authorization: …'`) or the file
//! an editor opens reaches no client.

use std::path::Path;

use wheel_proto::TermProgram;

/// How many trailing path components a path keeps on the wire.
const TAIL: usize = 4;

/// The program process `pid` runs, read from the system now.
pub fn program_of(pid: u32) -> Option<TermProgram> {
    let exe = process_exe(pid)?;
    let argv = crate::resume::process_args(pid).map(|(argv, _)| argv).unwrap_or_default();
    let cwd = crate::resume::process_cwd(pid);
    Some(reduce(&exe, &argv, cwd.as_deref(), &|p| p.is_file()))
}

/// `exe` and `argv` as names: the executable's file name and path tail, the first argument's file
/// name, and for a shell or an interpreter the first later argument that names an existing file
/// (relative ones resolved against `cwd`).
fn reduce(exe: &str, argv: &[String], cwd: Option<&str>, is_file: &dyn Fn(&Path) -> bool) -> TermProgram {
    let name = file_name(exe);
    let runs_scripts = wheel_proto::runs_scripts(&name);
    let script = argv.iter().skip(1).filter(|a| runs_scripts && !a.starts_with('-')).find_map(|arg| {
        let path = Path::new(arg);
        let full = match (path.is_absolute(), cwd) {
            (true, _) => path.to_path_buf(),
            (false, Some(cwd)) => Path::new(cwd).join(path),
            (false, None) => return None,
        };
        is_file(&full).then(|| tail(arg))
    });
    TermProgram {
        name,
        path: tail(exe),
        argv0: argv.first().map(|a| file_name(a).trim_start_matches('-').to_owned()).unwrap_or_default(),
        script,
    }
}

fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

/// The last `TAIL` components of `path`, without a leading `./`.
fn tail(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    parts[parts.len().saturating_sub(TAIL)..].join("/")
}

#[cfg(target_os = "macos")]
fn process_exe(pid: u32) -> Option<String> {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: proc_pidpath writes at most `buf.len()` bytes into `buf`, which this frame owns.
    let n = unsafe { libc::proc_pidpath(pid as libc::c_int, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
}

#[cfg(not(target_os = "macos"))]
fn process_exe(pid: u32) -> Option<String> {
    match std::fs::read_link(format!("/proc/{pid}/exe")) {
        Ok(path) => Some(path.display().to_string()),
        // Another user's process (`sudo`) hides its executable; its name is still readable.
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|name| name.trim_end().to_owned())
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn names_only_and_the_script_an_interpreter_runs() {
        let files = |p: &Path| p == Path::new("/w/tools/ladybird.py") || p == Path::new("/usr/lib/node_modules/pi-coding-agent/dist/cli.js");
        let py = reduce("/opt/homebrew/bin/python3.12", &argv(&["python3", "-u", "tools/ladybird.py", "--port", "8"]), Some("/w"), &files);
        assert_eq!(py, TermProgram { name: "python3.12".into(), path: "opt/homebrew/bin/python3.12".into(), argv0: "python3".into(), script: Some("tools/ladybird.py".into()) });
        let pi = reduce("/usr/bin/node", &argv(&["node", "/usr/lib/node_modules/pi-coding-agent/dist/cli.js"]), None, &files);
        assert_eq!(pi.script.as_deref(), Some("node_modules/pi-coding-agent/dist/cli.js"));
    }

    #[test]
    fn an_argument_that_is_no_file_never_leaves() {
        let curl = reduce("/usr/bin/curl", &argv(&["curl", "-H", "Authorization: Bearer secret", "https://x"]), Some("/w"), &|_| false);
        assert_eq!(curl, TermProgram { name: "curl".into(), path: "usr/bin/curl".into(), argv0: "curl".into(), script: None });
        let login = reduce("/bin/zsh", &argv(&["-zsh"]), None, &|_| true);
        assert_eq!((login.argv0.as_str(), login.script), ("zsh", None));
        let vim = reduce("/usr/bin/vim", &argv(&["vim", "/Users/me/Documents/draft.md"]), None, &|_| true);
        assert_eq!(vim.script, None, "the file an editor opens is no script");
    }
}
