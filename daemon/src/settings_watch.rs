//! A hand edit of a `wheel.toml` reaches clients. wheeld watches this machine's file and the
//! `wheel.toml` of every open space, and when one changes sends every client the same `Settings`
//! message a `setting_set` sends, so the chat's text size and the Settings window follow an
//! editor, a `sed` or an agent without a restart.
//!
//! The change is found by comparing what each scope's files say now with what clients were last
//! told, so a write wheeld made itself (already broadcast by `setting_set`) and a save that changes
//! nothing send nothing. The lock on `settings_seen` is held from reading the files until the
//! record and the broadcast are done, and across wheeld's own writes, so one write is sent once. A file that no longer parses keeps the values clients last saw and
//! carries the parse error as each setting's `problem`.
use crate::spaces::SpaceDir;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use notify::{EventKind, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use wheel_proto::{ServerMsg, SettingInfo};

use crate::server::AppState;
use crate::spaces::Spaces;

/// The running watch: the directories it covers, and the task that owns its watchers.
pub(crate) struct Watch {
    spaces: Vec<(String, String)>,
    task: JoinHandle<()>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        // The task owns the watchers, so ending it stops the watch.
        self.task.abort();
    }
}

/// What each scope (`None` is the machine view, `Some(id)` a space) last showed clients.
pub(crate) type Seen = HashMap<Option<String>, Vec<SettingInfo>>;

impl AppState {
    /// Watch the files for the spaces that exist now. Call from inside the tokio runtime.
    pub fn sync_settings_watch(&self) {
        let spaces = self.spaces.lock().unwrap();
        self.sync_settings_watch_with(&spaces);
    }

    /// [`AppState::sync_settings_watch`] with the spaces lock already held: restarts the watch
    /// when the set of spaces and their directories is not the one being watched.
    pub(crate) fn sync_settings_watch_with(&self, spaces: &Spaces) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mut now: Vec<(String, String)> = spaces
            .spaces
            .iter()
            .map(|s| (s.id.clone(), s.dir()))
            .collect();
        now.sort();
        let mut watch = self.settings_watch.lock().unwrap();
        if watch.as_ref().is_some_and(|w| w.spaces == now) {
            return;
        }
        let machine = self.machine_file();
        let mut files = vec![machine.clone()];
        files.extend(now.iter().flat_map(|(_, cwd)| crate::spaces::project_files(cwd)));
        files.sort();
        files.dedup();
        let (mut watchers, mut rx) = match watch_paths(&files) {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!(error = %e, "could not watch the wheel.toml files; a hand edit shows only after a restart");
                return;
            }
        };
        tracing::info!(files = files.len(), machine = %machine.display(), "settings watch started");
        let me = self.me.clone();
        let task = runtime.spawn(async move {
            // Held for the task's life: dropping it ends the watch.
            let _watchers = &mut watchers;
            let Some(state) = me.upgrade() else { return };
            // The baseline: what clients would be told now, so the first edit is a difference.
            {
                let state = state.clone();
                let _ = tokio::task::spawn_blocking(move || state.settings_baseline()).await;
            }
            drop(state);
            while let Some(first) = rx.recv().await {
                let mut touched = BTreeSet::from([first]);
                // A save is often several writes; one look covers them.
                touched.extend(
                    crate::fswatch::settle(&mut rx, crate::web::DEBOUNCE, crate::web::SETTLE_MOST).await,
                );
                let Some(state) = me.upgrade() else { return };
                let _ = tokio::task::spawn_blocking(move || state.settings_files_changed(&touched))
                    .await;
            }
        });
        *watch = Some(Watch { spaces: now, task });
    }

    /// Whether the watch has its baseline for every scope: an edit from now on is told to clients.
    pub fn settings_baselined(&self) -> bool {
        let seen = self.settings_seen.lock().unwrap();
        self.settings_scopes().iter().all(|scope| seen.contains_key(scope))
    }

    /// Remember what every scope resolves to now, for scopes not yet remembered.
    fn settings_baseline(&self) {
        let mut seen = self.settings_seen.lock().unwrap();
        let scopes = self.settings_scopes();
        seen.retain(|k, _| scopes.contains(k));
        for scope in scopes {
            if seen.contains_key(&scope) {
                continue;
            }
            if let Ok((_, list)) = self.settings_ls(scope.as_deref()) {
                self.after_resolve();
                seen.insert(scope, list);
            }
        }
    }

    /// The machine view and every space.
    fn settings_scopes(&self) -> Vec<Option<String>> {
        let spaces = self.spaces.lock().unwrap();
        std::iter::once(None)
            .chain(spaces.spaces.iter().map(|s| Some(s.id.clone())))
            .collect()
    }

    /// `touched` changed on disk: tell every client what now differs, and log it.
    fn settings_files_changed(&self, touched: &BTreeSet<PathBuf>) {
        let machine = self.machine_file();
        let mut changed_keys: BTreeSet<String> = BTreeSet::new();
        let mut problems: Vec<String> = Vec::new();
        let mut board_changed = false;
        let mut seen_all = self.settings_seen.lock().unwrap();
        for scope in self.settings_scopes() {
            let Ok((_, fresh)) = self.settings_ls(scope.as_deref()) else {
                continue;
            };
            self.after_resolve();
            let seen = seen_all.get(&scope).cloned();
            let list = match (&seen, self.settings_broken(scope.as_deref(), &machine)) {
                // The file no longer parses: keep what clients last saw, and say why.
                (Some(seen), Some(why)) => {
                    problems.push(why.clone());
                    seen.iter()
                        .cloned()
                        .map(|mut s| {
                            s.problem = Some(why.clone());
                            s
                        })
                        .collect()
                }
                _ => fresh,
            };
            let differ: Vec<String> = match &seen {
                Some(seen) => list
                    .iter()
                    .zip(seen.iter())
                    .filter(|(a, b)| files_differ(a, b))
                    .map(|(a, _)| a.key.clone())
                    .collect(),
                None => Vec::new(),
            };
            // By value: a file that stops parsing changes every `problem` and no value.
            board_changed |= seen.as_ref().is_some_and(|seen| {
                list.iter().zip(seen).any(|(a, b)| a.key.starts_with("usage.") && a.value != b.value)
            });
            seen_all.insert(scope.clone(), list.clone());
            if seen.is_some() && !differ.is_empty() {
                changed_keys.extend(differ);
                let _ = self.global.send(ServerMsg::Settings {
                    req: None,
                    space: scope,
                    settings: list,
                });
            }
        }
        drop(seen_all);
        // The board carries what the `usage.*` settings say, so it goes out with them.
        if board_changed {
            self.usage_changed();
        }
        let paths = touched
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let keys = changed_keys.into_iter().collect::<Vec<_>>().join(", ");
        if keys.is_empty() {
            tracing::info!(path = %paths, "settings file touched; no setting changed");
        } else {
            tracing::info!("settings file changed {paths}: {keys}");
        }
        for why in problems {
            tracing::warn!(%why, "a wheel.toml does not parse; the last good settings stay in force");
        }
    }

    /// Why a file feeding `scope` cannot be used, when one cannot be read or parsed.
    fn settings_broken(&self, scope: Option<&str>, machine: &Path) -> Option<String> {
        let mut files = vec![machine.to_path_buf()];
        if let Ok(Some((_, cwd))) = self.settings_space(scope) {
            files.extend(crate::spaces::project_files(&cwd));
        }
        files.iter().find_map(|path| {
            let text = match std::fs::read_to_string(path) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
                Err(e) => return Some(format!("{} cannot be read: {e}", path.display())),
            };
            toml::from_str::<toml::Table>(&text)
                .err()
                .map(|e| format!("{} is not valid TOML: {e}", path.display()))
        })
    }

    /// Run a write of wheeld's own and tell every client its result. The watch cannot look at
    /// the files in between, so it never sends the same write too.
    pub(crate) fn settings_write_and_tell(
        &self,
        write: impl FnOnce() -> Result<(Option<String>, Vec<SettingInfo>), String>,
    ) -> Result<(Option<String>, Vec<SettingInfo>), String> {
        let mut seen = self.settings_seen.lock().unwrap();
        let (space, settings) = write()?;
        seen.insert(space.clone(), settings.clone());
        // A machine-wide write changes what every other space resolves to as well; they are
        // remembered as they now are, so the watch does not send the same write again.
        for scope in self.settings_scopes() {
            if scope != space {
                if let Ok((_, list)) = self.settings_ls(scope.as_deref()) {
                    seen.insert(scope, list);
                }
            }
        }
        let _ = self.global.send(ServerMsg::Settings {
            req: None,
            space: space.clone(),
            settings: settings.clone(),
        });
        Ok((space, settings))
    }

    /// Where a test acts between reading the files and recording what they said.
    fn after_resolve(&self) {
        #[cfg(test)]
        if let Some(hook) = self.after_resolve.lock().unwrap().take() {
            hook();
        }
    }
}

/// Whether the files say something else about a setting. A default can move with no file written
/// (`spaces.roots` follows the recent spaces), so neither it nor a value taken from it counts.
fn files_differ(a: &SettingInfo, b: &SettingInfo) -> bool {
    a.origin != b.origin || a.machine != b.machine || a.project != b.project || a.problem != b.problem
}

/// Watch the folders holding `files`, sending the path of each file touched. Folders rather than
/// files, because an editor replaces a file by renaming a new one onto it.
fn watch_paths(
    files: &[PathBuf],
) -> Result<
    (
        Vec<crate::fswatch::Handle>,
        mpsc::UnboundedReceiver<PathBuf>,
    ),
    String,
> {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut watchers = Vec::new();
    let mut folders = HashSet::new();
    let mut real: HashMap<PathBuf, PathBuf> = HashMap::new();
    for file in files {
        let Some(parent) = file.parent() else {
            continue;
        };
        let Ok(parent) = parent.canonicalize() else {
            // A space whose directory is gone has nothing to watch.
            continue;
        };
        let Some(name) = file.file_name() else {
            continue;
        };
        real.insert(parent.join(name), file.clone());
        folders.insert(parent);
    }
    for folder in folders {
        let (tx, real) = (tx.clone(), real.clone());
        let mut watcher =
            crate::fswatch::watcher(move |event: notify::Result<notify::Event>| {
                let Ok(event) = event else { return };
                if matches!(event.kind, EventKind::Access(_)) {
                    return;
                }
                for path in &event.paths {
                    if let Some(file) = real.get(path) {
                        let _ = tx.send(file.clone());
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        watcher
            .watch(&folder, RecursiveMode::NonRecursive)
            .map_err(|e| format!("{}: {e}", folder.display()))?;
        watchers.push(watcher);
    }
    Ok((watchers, rx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::Arc;
    use std::time::Duration;

    const KEY: &str = "browser.homepage";
    const URL: &str = "https://one.example";

    fn state(name: &str) -> (Arc<AppState>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("wheel-settings-once-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new("/dev/null".into(), "t".into(), dir.clone(), "/usr/bin/false".into());
        (state, dir)
    }

    fn set(state: &AppState) {
        state.settings_write_and_tell(|| state.setting_set(KEY, URL, None, true)).unwrap();
    }

    /// Start `run` on another thread, and give it time to finish if nothing holds it back.
    fn meanwhile(state: &Arc<AppState>, run: fn(&AppState)) -> Receiver<()> {
        let (done, finished) = channel();
        let state = state.clone();
        std::thread::spawn(move || {
            run(&state);
            done.send(()).unwrap();
        });
        let _ = finished.recv_timeout(Duration::from_millis(200));
        finished
    }

    fn look(state: &AppState) {
        state.settings_files_changed(&BTreeSet::new());
    }

    fn sent(rx: &mut tokio::sync::broadcast::Receiver<ServerMsg>) -> usize {
        std::iter::from_fn(|| rx.try_recv().ok()).filter(|m| matches!(m, ServerMsg::Settings { .. })).count()
    }

    #[test]
    fn the_watch_looking_between_a_write_and_its_broadcast_sends_nothing_more() {
        let (state, dir) = state("watch-first");
        state.settings_baseline();
        let mut rx = state.global.subscribe();
        let mut watch = None;
        state
            .settings_write_and_tell(|| {
                let written = state.setting_set(KEY, URL, None, true);
                watch = Some(meanwhile(&state, look));
                written
            })
            .unwrap();
        watch.unwrap().recv_timeout(crate::test_support::HANG).unwrap();
        assert_eq!(sent(&mut rx), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_write_during_the_baseline_is_not_sent_again() {
        let (state, dir) = state("baseline");
        let mut rx = state.global.subscribe();
        let (tx, write) = channel();
        let other = state.clone();
        *state.after_resolve.lock().unwrap() = Some(Box::new(move || tx.send(meanwhile(&other, set)).unwrap()));
        state.settings_baseline();
        write.recv().unwrap().recv_timeout(crate::test_support::HANG).unwrap();
        look(&state);
        assert_eq!(sent(&mut rx), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_write_while_the_watch_is_looking_is_sent_once() {
        let (state, dir) = state("watch-stale");
        state.settings_baseline();
        let mut rx = state.global.subscribe();
        let (tx, write) = channel();
        let other = state.clone();
        *state.after_resolve.lock().unwrap() = Some(Box::new(move || tx.send(meanwhile(&other, set)).unwrap()));
        look(&state);
        write.recv().unwrap().recv_timeout(crate::test_support::HANG).unwrap();
        look(&state);
        assert_eq!(sent(&mut rx), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_default_that_moved_as_a_space_opened_is_not_a_write() {
        let (state, dir) = state("roots");
        set(&state);
        let mut rx = state.global.subscribe();
        let before = state.default_roots();
        state.record_recent(&dir.join("proj").display().to_string());
        assert_ne!(state.default_roots(), before);
        look(&state);
        assert_eq!(sent(&mut rx), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_hand_edit_is_broadcast() {
        let (state, dir) = state("hand");
        state.settings_baseline();
        let mut rx = state.global.subscribe();
        std::fs::write(state.machine_file(), format!("[browser]\nhomepage = \"{URL}\"\n")).unwrap();
        look(&state);
        look(&state);
        assert_eq!(sent(&mut rx), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
