//! The lists two built-in pages show, kept current. While a web pane shows the machine's `runner`
//! or `streams` artifact, wheeld watches this machine's `wheel.toml` and the pane's space's, and
//! pushes the page its list whenever either changes, so an edit by a person, an editor or an agent
//! shows without a Reload. The runner page gets the `[runner]` list `wheel run --json` prints; the
//! streams page gets its space's `[streams]` groups and each started group's recent lines, pushed
//! again whenever a group starts, emits a line or stops (ADR-0030).

use std::path::Path;

use serde_json::json;
use tokio::task::JoinHandle;
use wheel_proto::{ArtifactRef, ArtifactScope};

use crate::server::AppState;
use crate::settings::FILE;

/// The built-in whose page lists the `[runner]` table.
const RUNNER: &str = "runner";
/// The built-in whose page lists and runs the `[streams]` groups.
const STREAMS: &str = "streams";

/// How many of a group's latest lines the streams page is sent.
pub(crate) const PAGE_LINES: usize = 500;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Runner,
    Streams,
}

/// One pane's feed. Dropping it stops the watch.
pub(crate) struct Feed(JoinHandle<()>);

impl Drop for Feed {
    fn drop(&mut self) {
        // The task owns the watcher, so ending it stops the watch.
        self.0.abort();
    }
}

impl AppState {
    /// Start feeding web pane `pane`, in the space whose directory is `cwd`, when it shows the
    /// runner or the streams built-in, replacing any earlier feed of that pane; stop it when it
    /// shows anything else. Call from inside the tokio runtime.
    pub(crate) fn start_builtin_feed(&self, pane: &str, artifact: &ArtifactRef, cwd: &str) {
        let mut feeds = self.builtin_feeds.lock().unwrap();
        feeds.remove(pane);
        if artifact.scope() != ArtifactScope::Machine {
            return;
        }
        let page = match artifact.name() {
            RUNNER => Page::Runner,
            STREAMS => Page::Streams,
            _ => return,
        };
        let name = artifact.name().to_string();
        let (machine, project) = (self.machine_file.clone(), Path::new(cwd).join(FILE));
        let (mut watchers, mut rx) = match crate::web::watch_files(&[
            machine.clone(),
            project.clone(),
        ]) {
            Ok(watch) => watch,
            Err(e) => {
                tracing::warn!(%pane, page = %name, error = %e, "could not watch the wheel.toml files; the list updates only on Reload");
                return;
            }
        };
        tracing::info!(%pane, machine = %machine.display(), project = %project.display(), "{name} feed watching");
        let mut streams = (page == Page::Streams).then(|| self.streams.subscribe());
        let (me, id) = (self.me.clone(), pane.to_string());
        let task = tokio::spawn(async move {
            // Held for the task's life: dropping it ends the watch.
            let _watchers = &mut watchers;
            // What the streams page was last sent, so a wake that changed nothing in its space
            // (another space's group emitting) pushes nothing.
            let mut sent = String::new();
            let mut first = page == Page::Streams;
            loop {
                if !first {
                    tokio::select! {
                        got = rx.recv() => if got.is_none() { return },
                        got = async {
                            match streams.as_mut() {
                                Some(s) => s.changed().await,
                                None => std::future::pending().await,
                            }
                        } => if got.is_err() { return },
                    }
                    // A save is often several writes, and a busy group emits many times a second;
                    // one push covers them.
                    tokio::time::sleep(crate::web::DEBOUNCE).await;
                    while rx.try_recv().is_ok() {}
                    if let Some(s) = streams.as_mut() {
                        s.borrow_and_update();
                    }
                }
                first = false;
                let Some(state) = me.upgrade() else { return };
                let (pane, last) = (id.clone(), sent.clone());
                // Two file reads, off the runtime's threads.
                let pushed = tokio::task::spawn_blocking(move || match page {
                    Page::Runner => {
                        state.push_runners(&pane);
                        None
                    }
                    Page::Streams => state.push_streams(&pane, &last),
                })
                .await;
                if let Ok(Some(now)) = pushed {
                    sent = now;
                }
            }
        });
        feeds.insert(pane.to_string(), Feed(task));
    }

    /// Stop feeding web pane `pane`.
    pub(crate) fn stop_builtin_feed(&self, pane: &str) {
        if self.builtin_feeds.lock().unwrap().remove(pane).is_some() {
            tracing::info!(%pane, "builtin feed stopped");
        }
    }

    /// Push the `[runner]` list of web pane `pane`'s space to its page.
    fn push_runners(&self, pane: &str) {
        let Some((_, _, space)) = self.web_pane_artifact(pane) else {
            return;
        };
        let pushed = self.runner_ls(Some(&space)).and_then(|runners| {
            let count = runners.len();
            let value = serde_json::to_value(runners).map_err(|e| e.to_string())?;
            self.page(pane)?.push(value);
            Ok(count)
        });
        match pushed {
            Ok(count) => tracing::info!(%pane, %space, count, "runner list pushed"),
            Err(e) => tracing::warn!(%pane, %space, error = %e, "could not push the runner list"),
        }
    }

    /// Push web pane `pane`'s space's streams to its page unless they are what `sent` already
    /// holds; the pushed text when it pushed.
    fn push_streams(&self, pane: &str, sent: &str) -> Option<String> {
        let (_, _, space) = self.web_pane_artifact(pane)?;
        let value = match self.streams_page(&space) {
            Ok(value) => value,
            Err(e) => {
                tracing::warn!(%pane, %space, error = %e, "could not list the streams for the page");
                return None;
            }
        };
        let text = value.to_string();
        if text == sent {
            return None;
        }
        match self.page(pane) {
            Ok(page) => page.push(value),
            Err(e) => {
                tracing::warn!(%pane, %space, error = %e, "could not push the streams");
                return None;
            }
        }
        tracing::debug!(%pane, %space, bytes = text.len(), "streams pushed");
        Some(text)
    }

    /// What the streams page shows for `space`: `{groups, runs}`, where `groups` is what
    /// `wheel stream ls --json` prints and `runs` holds, for every group started since wheeld
    /// began, whether it runs, its file, its line count and its last [`PAGE_LINES`] lines.
    pub(crate) fn streams_page(&self, space: &str) -> Result<serde_json::Value, String> {
        let id = self.settings_space_id(Some(space))?;
        let groups = self.stream_ls(Some(&id))?;
        let mut runs = serde_json::Map::new();
        for g in &groups {
            if let Some(run) = self.streams.get(&id, &g.group) {
                let status = run.status();
                runs.insert(
                    g.group.clone(),
                    json!({
                        "running": status.running,
                        "file": status.file,
                        "lines": status.lines,
                        "tail": run.recent(PAGE_LINES),
                    }),
                );
            }
        }
        Ok(json!({ "groups": groups, "runs": runs }))
    }
}
