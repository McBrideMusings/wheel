//! Whether a pane's saved command may be typed into a new shell. It is refused when it runs sudo,
//! su or doas, when it was seen running as root, and when a `[restore]` `deny` rule in a
//! `wheel.toml` matches it. An `allow` rule lifts the first two, and only this machine's file may
//! hold one: a project's file comes with its checkout, so it may only refuse more.
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Programs that run another as a different user.
const PRIVILEGED: [&str; 3] = ["sudo", "su", "doas"];
/// Programs that run the command named in their arguments, so any later word may be the program.
const WRAPPERS: [&str; 16] = [
    "builtin", "caffeinate", "command", "env", "exec", "flock", "ionice", "nice", "nocorrect",
    "noglob", "nohup", "setsid", "stdbuf", "time", "timeout", "xargs",
];
const SHELLS: [&str; 6] = ["bash", "dash", "fish", "ksh", "sh", "zsh"];
/// Shell words that may stand before a command's program.
const RESERVED: [&str; 8] = ["!", "do", "elif", "else", "if", "then", "until", "while"];

#[derive(Debug, Default)]
pub(crate) struct Rules {
    /// Each rule with the file that holds it.
    deny: Vec<(Vec<String>, PathBuf)>,
    allow: Vec<Vec<String>>,
    /// Why a file's rules are not known; nothing is typed again until it is fixed.
    unreadable: Option<String>,
}

impl Rules {
    /// The rules of this machine's `wheel.toml` and the `deny` rules of the project's.
    pub(crate) fn read(machine: &Path, project: &[PathBuf]) -> Rules {
        let mut rules = Rules::default();
        rules.add(machine, true);
        for file in project.iter().filter(|f| *f != machine) {
            rules.add(file, false);
        }
        rules
    }

    fn add(&mut self, file: &Path, machine: bool) {
        if let Err(e) = self.try_add(file, machine) {
            self.unreadable.get_or_insert(format!("the rules in {} cannot be read: {e}", file.display()));
        }
    }

    fn try_add(&mut self, file: &Path, machine: bool) -> Result<(), String> {
        let text = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        let table: toml::Table = toml::from_str(&text).map_err(|e| e.message().to_string())?;
        let Some(restore) = table.get("restore") else { return Ok(()) };
        let restore = restore.as_table().ok_or("`restore` is not a table")?;
        let list = |key: &str| -> Result<Vec<Vec<String>>, String> {
            let Some(value) = restore.get(key) else { return Ok(Vec::new()) };
            let wrong = || format!("`restore.{key}` is not a list of strings");
            value
                .as_array()
                .ok_or_else(wrong)?
                .iter()
                .map(|v| v.as_str().map(crate::claude::words).ok_or_else(wrong))
                .filter(|rule| !matches!(rule, Ok(words) if words.is_empty()))
                .collect()
        };
        self.deny.extend(list("deny")?.into_iter().map(|rule| (rule, file.to_path_buf())));
        if machine {
            self.allow.extend(list("allow")?);
        }
        Ok(())
    }
}

/// Why `command` must not be typed again, or None when it may.
pub(crate) fn refusal(command: &str, ran_as_root: bool, rules: &Rules) -> Option<String> {
    if let Some(why) = &rules.unreadable {
        return Some(why.clone());
    }
    let mut commands = Vec::new();
    simple_commands(command, 0, &mut commands);
    for words in &commands {
        for head in heads(words) {
            if let Some((rule, file)) = rules.deny.iter().find(|(rule, _)| matches(rule, head)) {
                return Some(format!("the deny rule \"{}\" in {} matches it", rule.join(" "), file.display()));
            }
        }
    }
    let allowed = |words: &[String]| rules.allow.iter().any(|rule| matches(rule, words));
    for words in commands.iter().filter(|words| !allowed(words)) {
        if let Some(head) = heads(words).find(|head| PRIVILEGED.contains(&name(&head[0]))) {
            return Some(format!("it runs {}", name(&head[0])));
        }
    }
    // `cd` is the shell's own, so it is never what ran as root.
    (ran_as_root && !commands.iter().all(|words| words[0] == "cd" || allowed(words))).then(|| "it ran as root".into())
}

/// The commands a shell line runs, each as its words from the program on: split at `;`, `&`, `|`,
/// parentheses and newlines, with those inside `sh -c`, `eval` and command substitutions added.
fn simple_commands(line: &str, depth: usize, out: &mut Vec<Vec<String>>) {
    let mut parts = vec![String::new()];
    let mut quote = None;
    let mut escaped = false;
    let mut last = ' ';
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        let part = parts.last_mut().expect("never empty");
        if escaped {
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
        // The `&` of `2>&1` and `&>log` belongs to a redirection.
        } else if ";|()`\n".contains(c) || (c == '&' && !"<>".contains(last) && chars.peek() != Some(&'>')) {
            parts.push(String::new());
            last = c;
            continue;
        }
        part.push(c);
        last = c;
    }
    for part in parts {
        let mut words = crate::claude::words(&part);
        let mut inner = Vec::new();
        // A substitution inside double quotes did not split the line above, an assignment's too.
        for word in &words {
            inner.extend(word.split_once("$(").map(|(_, rest)| rest.to_string()));
            inner.extend(word.split_once('`').map(|(_, rest)| rest.to_string()));
        }
        let start = words
            .iter()
            .position(|w| !RESERVED.contains(&w.as_str()) && w != "{" && !is_assignment(w))
            .unwrap_or(words.len());
        let words = words.split_off(start);
        if !words.is_empty() {
            for head in heads(&words) {
                let program = name(&head[0]);
                if SHELLS.contains(&program) {
                    let flag = head.iter().position(|w| w.starts_with('-') && !w.starts_with("--") && w.contains('c'));
                    inner.extend(flag.and_then(|at| head.get(at + 1)).cloned());
                } else if program == "eval" {
                    inner.push(head[1..].join(" "));
                }
            }
            out.push(words);
        }
        if depth < 4 {
            for line in inner {
                simple_commands(&line, depth + 1, out);
            }
        }
    }
}

/// Where a program may stand in a command: its first word, and after a wrapper every later one.
fn heads(words: &[String]) -> impl Iterator<Item = &[String]> {
    let count = if WRAPPERS.contains(&name(&words[0])) { words.len() } else { 1 };
    (0..count).map(move |at| &words[at..])
}

fn name(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(key, _)| {
        let key = key.strip_suffix('+').unwrap_or(key);
        !key.is_empty()
            && !key.starts_with(|c: char| c.is_ascii_digit())
            && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Whether `words` begin with `rule`'s words. `*` in a rule's word stands for any text, and the
/// first word also matches the program's name without its folder.
fn matches(rule: &[String], words: &[String]) -> bool {
    rule.len() <= words.len()
        && rule.iter().zip(words).enumerate().all(|(at, (pattern, word))| {
            glob(pattern, word) || (at == 0 && glob(pattern, name(word)))
        })
}

fn glob(pattern: &str, word: &str) -> bool {
    let mut pieces = pattern.split('*');
    let first = pieces.next().unwrap_or_default();
    let Some(mut rest) = word.strip_prefix(first) else { return false };
    let mut pieces: Vec<&str> = pieces.collect();
    let Some(last) = pieces.pop() else { return rest.is_empty() };
    for piece in pieces {
        let Some(at) = rest.find(piece) else { return false };
        rest = &rest[at + piece.len()..];
    }
    rest.ends_with(last)
}

/// Which of the process groups `groups` hold a process running as root.
#[cfg(target_os = "macos")]
pub(crate) fn root_groups(groups: &HashSet<u32>) -> HashSet<u32> {
    let runs_root = |group: u32| {
        let mut pids = [0 as libc::pid_t; 256];
        // SAFETY: the call writes at most the given number of bytes into `pids`.
        let count = unsafe {
            libc::proc_listpgrppids(group as libc::pid_t, pids.as_mut_ptr().cast(), std::mem::size_of_val(&pids) as libc::c_int)
        };
        pids.iter().take(usize::try_from(count).unwrap_or(0)).any(|&pid| effective_uid(pid as u32) == Some(0))
    };
    groups.iter().copied().filter(|g| runs_root(*g)).collect()
}

/// The effective user of process `pid`; the short form is readable for another user's process.
#[cfg(target_os = "macos")]
fn effective_uid(pid: u32) -> Option<u32> {
    // SAFETY: an all-zero proc_bsdshortinfo is a valid value.
    let mut info: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdshortinfo>() as libc::c_int;
    // SAFETY: proc_pidinfo writes at most `size` bytes into `info`, which this frame owns.
    let got = unsafe {
        libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDT_SHORTBSDINFO, 0, (&mut info as *mut libc::proc_bsdshortinfo).cast(), size)
    };
    (got == size).then_some(info.pbsi_uid)
}

/// Which of the process groups `groups` hold a process running as root, in one pass over `/proc`.
#[cfg(not(target_os = "macos"))]
pub(crate) fn root_groups(groups: &HashSet<u32>) -> HashSet<u32> {
    let mut found = HashSet::new();
    if groups.is_empty() {
        return found;
    }
    let Ok(entries) = std::fs::read_dir("/proc") else { return found };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        // SAFETY: getpgid takes a pid and touches no memory of ours.
        let group = u32::try_from(unsafe { libc::getpgid(pid as libc::pid_t) }).ok();
        if let Some(group) = group.filter(|g| groups.contains(g)) {
            if effective_uid(pid) == Some(0) {
                found.insert(group);
            }
        }
    }
    found
}

#[cfg(not(target_os = "macos"))]
fn effective_uid(pid: u32) -> Option<u32> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    status.lines().find_map(|l| l.strip_prefix("Uid:"))?.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(command: &str) -> bool {
        refusal(command, false, &Rules::default()).is_some()
    }

    #[test]
    fn a_command_that_changes_user_is_refused_wherever_it_stands() {
        for command in [
            "sudo systemctl restart caddy",
            "/usr/bin/sudo -E make",
            "cd /srv && sudo ./run",
            "FOO=1 su -c ls",
            "nohup doas httpd &",
            "env -i sudo ls",
            "bash -lc 'echo; sudo ls'",
            "echo \"$(sudo cat key)\"",
            "if true; then sudo ls; fi",
            "eval \"sudo ls\"",
            "make 2>&1 | sudo tee log",
            "TOKEN=\"$(sudo cat key)\" npm start",
            "KEY=`sudo cat key`",
            "bash -cx 'sudo ls'",
        ] {
            assert!(refused(command), "{command}");
        }
    }

    #[test]
    fn a_plain_command_is_typed() {
        for command in ["npm run dev", "grep sudo /var/log/auth.log", "echo 'a; sudo b'", "make serve >log 2>&1 &", "surge"] {
            assert!(!refused(command), "{command}");
        }
    }

    #[test]
    fn a_command_seen_as_root_is_refused() {
        assert_eq!(refusal("./deploy.sh", true, &Rules::default()).as_deref(), Some("it ran as root"));
    }

    #[test]
    fn rules_deny_and_allow_and_a_project_cannot_allow() {
        let tmp = tempfile::tempdir().unwrap();
        let machine = tmp.path().join("machine.toml");
        let project = tmp.path().join("wheel.toml");
        std::fs::write(&machine, "[restore]\nallow = [\"sudo tail\", \"./deploy.sh\"]\ndeny = [\"*terraform apply\"]\n").unwrap();
        std::fs::write(&project, "[restore]\ndeny = [\"npm run prod*\"]\nallow = [\"sudo rm\"]\n").unwrap();
        let rules = Rules::read(&machine, std::slice::from_ref(&project));
        let why = |command: &str| refusal(command, false, &rules);
        assert_eq!(why("npm run dev"), None);
        assert!(why("cd web && npm run production").unwrap().contains(&project.display().to_string()));
        assert!(why("nohup /opt/terraform apply").is_some());
        assert_eq!(why("sudo tail -f log"), None);
        assert!(why("sudo rm -rf build").is_some(), "a project's allow does nothing");
        assert!(why("sudo tail -f log; sudo reboot").is_some());
        assert_eq!(refusal("./deploy.sh", true, &rules), None);
        assert_eq!(refusal("cd /srv && ./deploy.sh", true, &rules), None, "cd is the shell's own");
        assert_eq!(refusal("cd /var/log && sudo tail -f log", true, &rules), None);

        std::fs::write(&project, "[restore]\ndeny = \"npm\"\n").unwrap();
        let broken = Rules::read(&machine, &[project]);
        assert!(refusal("ls", false, &broken).unwrap().contains("cannot be read"));
    }

    #[test]
    fn a_process_group_running_as_root_is_found() {
        assert_eq!(effective_uid(1), Some(0));
        // SAFETY: getpgrp and geteuid take nothing and cannot fail.
        let (own, uid) = unsafe { (libc::getpgrp() as u32, libc::geteuid()) };
        assert_eq!(root_groups(&[own].into()).contains(&own), uid == 0);
    }
}
