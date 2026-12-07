//! What the person's login shell sets each agent's home variable to, per primary checkout. Asking
//! means starting `shell -il`, which sources every startup file and takes seconds on a busy Mac, so
//! one shell run answers every harness's variable at once. The cache watches shell startup files
//! and kennel's configuration and timed routes. Two asks for one checkout never run shells
//! together and share an answer that can be checked, and only [`AT_ONCE`] shells run at once.

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use jiff::{
    Timestamp,
    civil::{Date, Time},
    tz::TimeZone,
};

use crate::resume::Harness;

/// Login shells asked at the same time: a restore asks once per checkout, and starting them all at
/// once on a busy Mac makes every one of them slow.
const AT_ONCE: usize = 2;

/// Files whose change can change the answer: the startup files zsh and bash read, and a direnv
/// file in the checkout itself.
// Other files sourced by the startup files are generally outside the cache stamp.
const STARTUP: [&str; 10] = [
    ".zshenv",
    ".zprofile",
    ".zshrc",
    ".zlogin",
    ".bash_profile",
    ".bash_login",
    ".profile",
    ".bashrc",
    ".config/direnv/direnvrc",
    ".direnvrc",
];
const SYSTEM: [&str; 6] = [
    "/etc/zshenv",
    "/etc/zprofile",
    "/etc/zshrc",
    "/etc/zlogin",
    "/etc/profile",
    "/etc/bashrc",
];

/// What every startup file looked like when an answer was given: its modification time, or none.
type Stamp = Vec<Option<SystemTime>>;

struct Answer {
    stamp: Stamp,
    /// The ZDOTDIR the shell set, where zsh read its startup files from; empty when unset.
    zdotdir: String,
    kennel: Kennel,
    kennel_stamp: Option<KennelStamp>,
    /// Each harness's home variable and the value the shell gave it, empty when unset.
    values: HashMap<&'static str, String>,
}

/// The last run for a checkout: its answer, or how it failed and when that run finished, so the
/// asks that queued behind a failed run take its failure rather than each running the shell again.
enum Last {
    Answered(Answer),
    Failed(crate::login_path::Failed, Instant),
}

type Slot = Arc<tokio::sync::Mutex<Option<Last>>>;

pub(crate) struct AgentHomes {
    slots: std::sync::Mutex<HashMap<(String, PathBuf), Slot>>,
    shells: tokio::sync::Semaphore,
}

impl Default for AgentHomes {
    fn default() -> Self {
        AgentHomes {
            slots: Default::default(),
            shells: tokio::sync::Semaphore::new(AT_ONCE),
        }
    }
}

/// The startup files' state for a shell started in `dir`: those under the home directory, those
/// under `zdotdir` (the ZDOTDIR the shell set, read by zsh in place of the home directory's) when
/// set, the system ones, and the checkout's `.envrc`.
fn stamp(dir: &Path, zdotdir: &str) -> Stamp {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let modified = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let relocated = (!zdotdir.is_empty()).then(|| PathBuf::from(zdotdir));
    STARTUP
        .iter()
        .map(|f| home.join(f))
        .chain(relocated.iter().flat_map(|z| STARTUP.iter().map(move |f| z.join(f))))
        .chain(SYSTEM.iter().map(PathBuf::from))
        .chain([dir.join(".envrc")])
        .map(modified)
        .collect()
}

/// Inputs to `kennel env`, as set by the login shell. Wheel uses them only to invalidate an
/// answer: the shell still decides whether to run kennel and how to combine its environment
/// with any other startup configuration.
struct Kennel {
    dir: PathBuf,
    tz: Option<String>,
}

#[derive(PartialEq, Eq)]
struct KennelStamp {
    config: Option<FileStamp>,
    routes: Option<FileStamp>,
    expired: usize,
}

/// Kennel updates the routes by renaming a new file over the old one. Inode and ctime also
/// catch replacement or edits that preserve the modification time.
type FileStamp = (u64, u64, i64, i64, SystemTime);

impl Kennel {
    fn new(cwd: &Path, dir: &str, home: &str, tz: Option<String>) -> Self {
        let dir = if dir.is_empty() {
            Path::new(home).join(".config/kennel")
        } else {
            cwd.join(dir)
        };
        Self { dir, tz }
    }

    /// None means a read failed. Another shell probe is safer than keeping an answer we can't check.
    fn stamp(&self, now: Timestamp) -> Option<KennelStamp> {
        fn file(path: &Path) -> std::io::Result<Option<FileStamp>> {
            match std::fs::metadata(path) {
                Ok(m) => Ok(Some((
                    m.dev(),
                    m.ino(),
                    m.ctime(),
                    m.ctime_nsec(),
                    m.modified()?,
                ))),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(err),
            }
        }

        let config = file(&self.dir.join("config.toml")).ok()?;
        let path = self.dir.join("routes");
        let routes = file(&path).ok()?;
        let mut expired = 0;
        if routes.is_some() {
            let rows = std::fs::read_to_string(path).ok()?;
            for line in rows.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
                let Some(last) = line.split_ascii_whitespace().next_back() else {
                    continue;
                };
                if let Some(expiry) = route_expiry(last, self.tz.as_deref()).ok()? {
                    expired += usize::from(expiry <= now);
                }
            }
        }
        Some(KennelStamp {
            config,
            routes,
            expired,
        })
    }
}

/// Kennel accepts an RFC 3339 instant or a final local calendar day. Wheel only reads the time
/// token. Route precedence, matching, time-based pruning and selection stay in the shell.
fn route_expiry(last: &str, tz: Option<&str>) -> Result<Option<Timestamp>, jiff::Error> {
    if let Ok(time) = last.parse::<Timestamp>() {
        return Ok(Some(time));
    }
    if last.len() != 10 {
        return Ok(None);
    }
    let Ok(day) = last.parse::<Date>() else {
        return Ok(None);
    };
    let zone = match tz {
        // Read the file kennel reads: jiff's system zone would follow wheeld's own TZ.
        None => match std::fs::read("/etc/localtime") {
            Ok(data) => TimeZone::tzif("localtime", &data)?,
            Err(_) => TimeZone::UTC,
        },
        Some("") => TimeZone::UTC,
        Some(name) => TimeZone::get(name.strip_prefix("/usr/share/zoneinfo/").unwrap_or(name))?,
    };
    Ok(Some(
        zone.to_ambiguous_zoned(day.tomorrow()?.to_datetime(Time::MIN))
            .unambiguous()?
            .timestamp(),
    ))
}

impl AgentHomes {
    /// The value `shell` started in `dir` gives `var`, from the cache while startup files and
    /// kennel routes agree with the previous probe, else from a new shell run that answers every
    /// harness's variable. `fresh` reports whether a shell ran, for the log.
    pub(crate) async fn value(
        &self,
        shell: &str,
        dir: &Path,
        var: &'static str,
    ) -> Result<(String, bool), crate::login_path::Failed> {
        let slot = self
            .slots
            .lock()
            .unwrap()
            .entry((shell.to_string(), dir.to_path_buf()))
            .or_default()
            .clone();
        let asked_at = Instant::now();
        let mut held = slot.lock().await;
        match held.as_ref() {
            Some(Last::Answered(answer))
                if answer.stamp == stamp(dir, &answer.zdotdir)
                    && answer.kennel_stamp.is_some()
                    && answer.kennel_stamp == answer.kennel.stamp(Timestamp::now()) =>
            {
                return Ok((answer.values.get(var).cloned().unwrap_or_default(), false));
            }
            Some(Last::Failed(failed, finished)) if *finished > asked_at => return Err(failed.clone()),
            _ => {}
        }
        let _shell = self.shells.acquire().await.expect("the semaphore is never closed");
        let daemon_kennel = Kennel::new(
            dir,
            &std::env::var("KENNEL_CONFIG_DIR").unwrap_or_default(),
            &std::env::var("HOME").unwrap_or_default(),
            std::env::var("TZ").ok(),
        );
        let previous_kennel = match held.as_ref() {
            Some(Last::Answered(answer)) => &answer.kennel,
            _ => &daemon_kennel,
        };
        let kennel_before = previous_kennel.stamp(Timestamp::now());
        let vars: Vec<&'static str> = Harness::ALL.iter().map(|h| h.home_var()).collect();
        let mut asked = vars.clone();
        asked.extend(["ZDOTDIR", "HOME", "KENNEL_CONFIG_DIR", "TZ", "TZ+x"]);
        let (program, at) = (shell.to_string(), dir.to_path_buf());
        let ran = tokio::task::spawn_blocking(move || {
            crate::login_path::probe_in(&program, &at, &asked, crate::login_path::LIMIT)
        })
        .await
        .map_err(|e| crate::login_path::Failed {
            why: format!("asking {shell} failed: {e}"),
            timed_out: false,
        })
        .and_then(|r| r);
        let mut values = match ran {
            Ok(values) => values,
            Err(failed) => {
                *held = Some(Last::Failed(failed.clone(), Instant::now()));
                return Err(failed);
            }
        };
        // probe_in adds the default marker, so `TZ+x` becomes `${TZ+x-}`.
        let has_tz = values.pop().as_deref() == Some("x-");
        let tz = values.pop().filter(|_| has_tz);
        let kennel_dir = values.pop().unwrap_or_default();
        let home = values.pop().unwrap_or_default();
        let zdotdir = values.pop().unwrap_or_default();
        let kennel = Kennel::new(dir, &kennel_dir, &home, tz);
        let kennel_stamp = kennel.stamp(Timestamp::now()).filter(|after| {
            // An edit or an expiry can race the probe. A newly discovered directory with
            // kennel files likewise has no before sample. In both cases ask again next time.
            if kennel.dir == previous_kennel.dir && kennel.tz == previous_kennel.tz {
                Some(after) == kennel_before.as_ref()
            } else {
                after.config.is_none() && after.routes.is_none()
            }
        });
        let answer = Answer {
            stamp: stamp(dir, &zdotdir),
            zdotdir,
            kennel,
            kennel_stamp,
            values: vars.into_iter().zip(values).collect(),
        };
        let value = answer.values.get(var).cloned().unwrap_or_default();
        *held = Some(Last::Answered(answer));
        Ok((value, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn a_kennel_route_expires_at_its_instant_or_after_its_last_local_day() {
        let rfc3339 = "2026-08-15T18:00:00Z".parse::<Timestamp>().unwrap();
        assert_eq!(
            route_expiry("2026-08-15T18:00:00Z", None).unwrap(),
            Some(rfc3339)
        );
        let next_midnight = "2026-08-16T04:00:00Z".parse::<Timestamp>().unwrap();
        assert_eq!(
            route_expiry("2026-08-15", Some("America/New_York")).unwrap(),
            Some(next_midnight)
        );
        assert!(route_expiry("2026-08-15", None).unwrap().is_some());
        assert_eq!(route_expiry("work:codex", None).unwrap(), None);
    }

    #[test]
    fn an_expiry_changes_the_stamp_without_a_file_write() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("routes"),
            "/checkout with spaces work:codex 2026-08-15T18:00:00Z\n",
        )
        .unwrap();
        let kennel = Kennel {
            dir: root.path().to_path_buf(),
            tz: None,
        };
        let before = kennel
            .stamp("2026-08-15T17:59:59Z".parse().unwrap())
            .unwrap();
        let after = kennel
            .stamp("2026-08-15T18:00:00Z".parse().unwrap())
            .unwrap();
        assert_eq!(before.routes, after.routes);
        assert_eq!(before.expired, 0);
        assert_eq!(after.expired, 1);
    }

    #[tokio::test]
    async fn a_route_file_created_replaced_or_removed_in_the_shells_config_dir_invalidates_homes() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let shell = dir.join("shell");
        std::fs::write(
            &shell,
            r#"#!/bin/sh
export KENNEL_CONFIG_DIR=kennel
export CODEX_HOME=/default
if [ -f kennel/routes ]; then read -r path profile < kennel/routes; export CODEX_HOME=/$profile; fi
eval "$2"
"#,
        )
        .unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let shell = shell.to_str().unwrap();
        let homes = AgentHomes::default();
        let ask = || homes.value(shell, dir, "CODEX_HOME");
        assert_eq!(ask().await.unwrap(), ("/default".into(), true));
        assert_eq!(ask().await.unwrap(), ("/default".into(), false));

        let config = dir.join("kennel");
        std::fs::create_dir(&config).unwrap();
        let routes = config.join("routes");
        std::fs::write(&routes, "/example personal\n").unwrap();
        assert_eq!(ask().await.unwrap(), ("/personal".into(), true));
        assert_eq!(ask().await.unwrap(), ("/personal".into(), false));

        let replacement = config.join(".routes-new");
        std::fs::write(&replacement, "/example work\n").unwrap();
        std::fs::rename(&replacement, &routes).unwrap();
        assert_eq!(ask().await.unwrap(), ("/work".into(), true));
        std::fs::remove_file(routes).unwrap();
        assert_eq!(ask().await.unwrap(), ("/default".into(), true));
    }

    #[tokio::test]
    async fn one_shell_run_answers_every_ask_until_a_startup_file_changes() {
        let root = std::env::temp_dir().join(format!("wheel-agent-homes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let runs = root.join("runs");
        let shell = root.join("shell");
        std::fs::write(
            &shell,
            format!(
                "#!/bin/sh\necho x >> '{}'\nexport CLAUDE_CONFIG_DIR=/c CODEX_HOME=/x ZDOTDIR='{}'\neval \"$2\"\n",
                runs.display(),
                root.join("zd").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let shell = shell.display().to_string();
        let homes = AgentHomes::default();
        let count = || std::fs::read_to_string(&runs).map_or(0, |s| s.lines().count());

        let asks = futures_util::future::join_all((0..4).map(|_| homes.value(&shell, &root, "CLAUDE_CONFIG_DIR"))).await;
        for ask in asks {
            assert_eq!(ask.unwrap().0, "/c");
        }
        assert_eq!(homes.value(&shell, &root, "CODEX_HOME").await.unwrap(), ("/x".into(), false));
        assert_eq!(homes.value(&shell, &root, "PI_CODING_AGENT_DIR").await.unwrap(), (String::new(), false));
        assert_eq!(count(), 1, "five asks for one checkout ran the shell more than once");

        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(root.join(".envrc"), "").unwrap();
        assert_eq!(homes.value(&shell, &root, "CLAUDE_CONFIG_DIR").await.unwrap(), ("/c".into(), true));
        assert_eq!(count(), 2, "a changed startup file did not ask the shell again");

        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::create_dir_all(root.join("zd")).unwrap();
        std::fs::write(root.join("zd").join(".zshrc"), "").unwrap();
        assert_eq!(homes.value(&shell, &root, "CLAUDE_CONFIG_DIR").await.unwrap(), ("/c".into(), true));
        assert_eq!(count(), 3, "a changed .zshrc under the shell's ZDOTDIR did not ask the shell again");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[tokio::test]
    async fn asks_queued_behind_a_failed_run_take_its_failure() {
        let root = std::env::temp_dir().join(format!("wheel-agent-homes-fail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let runs = root.join("runs");
        let shell = root.join("shell");
        std::fs::write(&shell, format!("#!/bin/sh\necho x >> '{}'\nsleep 0.3\nexit 1\n", runs.display())).unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let shell = shell.display().to_string();
        let homes = AgentHomes::default();

        let asks = futures_util::future::join_all((0..3).map(|_| homes.value(&shell, &root, "CLAUDE_CONFIG_DIR"))).await;
        assert!(asks.iter().all(Result::is_err));
        let count = std::fs::read_to_string(&runs).map_or(0, |s| s.lines().count());
        assert_eq!(count, 1, "asks queued behind a failed run each ran the shell");
        assert!(homes.value(&shell, &root, "CLAUDE_CONFIG_DIR").await.is_err());
        let count = std::fs::read_to_string(&runs).map_or(0, |s| s.lines().count());
        assert_eq!(count, 2, "an ask after the failure did not try the shell again");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
