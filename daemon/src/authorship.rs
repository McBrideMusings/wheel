//! Who made each artifact and who changed it since: one JSON line per event in the log of the
//! scope that holds it, `artifact-log.jsonl` beside the folder its artifacts are made in (the
//! space's `.wheel/`, or the instance directory). A `made` line comes from `artifact new`, which
//! names the pane it ran in; a `changed` line from an agent pane's finished file edit whose path
//! lies in an artifact's folder, read from the agent's own events, so two agents working at once
//! are never confused. Outside the artifact's folder, so writing it reloads no pane.
use crate::spaces::SpaceDir;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use wheel_proto::{ArtifactAction, ArtifactEvent, ArtifactScope, Node, PaneKind};

use crate::server::AppState;

pub(crate) const LOG: &str = "artifact-log.jsonl";

/// One line of the log: an event and the artifact it is about.
#[derive(Serialize, Deserialize)]
struct Line {
    artifact: String,
    #[serde(flatten)]
    event: ArtifactEvent,
}

/// Held while a line is appended, so two writers never interleave one.
static APPEND: Mutex<()> = Mutex::new(());

/// The log `scope`'s artifacts are recorded in, for a space whose directory is `cwd`.
fn log_file(scope: ArtifactScope, cwd: &str, machine_file: &Path) -> PathBuf {
    let (base, root) = crate::artifacts::default_root(scope, cwd, machine_file);
    root.parent().unwrap_or(&base).join(LOG)
}

/// Add `event` about `artifact` to `file`.
fn append(file: &Path, artifact: &str, event: ArtifactEvent) -> Result<(), String> {
    let mut line = serde_json::to_string(&Line { artifact: artifact.into(), event }).map_err(|e| e.to_string())?;
    line.push('\n');
    let _one = APPEND.lock().unwrap();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("make {}: {e}", dir.display()))?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .and_then(|mut f| f.write_all(line.as_bytes()))
        .map_err(|e| format!("append to {}: {e}", file.display()))
}

/// The history of `artifact` in `file`: its lines since its entry was last made or deleted, so a
/// name deleted and made again, or added by hand, starts over. A line that does not parse is
/// skipped.
fn history(file: &Path, artifact: &str) -> Vec<ArtifactEvent> {
    let Ok(text) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    let mut events = Vec::new();
    for line in text.lines().filter_map(|l| serde_json::from_str::<Line>(l).ok()) {
        if line.artifact != artifact {
            continue;
        }
        match line.event.action {
            ArtifactAction::Removed => events.clear(),
            ArtifactAction::Made => {
                events.clear();
                events.push(line.event);
            }
            ArtifactAction::Changed => events.push(line.event),
        }
    }
    events
}

/// The leaf of `pane` in `node`'s tree.
pub(crate) fn leaf<'a>(node: &'a Node, pane: &str) -> Option<&'a Node> {
    match node {
        Node::Pane { id, .. } => (id == pane).then_some(node),
        Node::Split { a, b, .. } => leaf(a, pane).or_else(|| leaf(b, pane)),
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl AppState {
    /// An event naming who is in `pane` now, and the project of the pane; none for
    /// a pane no space holds.
    fn author(&self, pane: &str, action: ArtifactAction) -> Option<(String, ArtifactEvent)> {
        let spaces = self.spaces.lock().unwrap();
        spaces.spaces.iter().find_map(|space| {
            let Node::Pane { kind, name, title, .. } = space.trees().find_map(|t| leaf(t, pane))? else {
                return None;
            };
            let (agent, harness, conversation) = match kind {
                PaneKind::Agent { agent, harness, conversation, .. } => {
                    (Some(agent.clone()), Some(harness.clone()), conversation.clone())
                }
                PaneKind::Terminal { agent: Some(a), .. } => (Some(a.name.clone()), None, Some(a.conversation.clone())),
                _ => (None, None, None),
            };
            let event = ArtifactEvent {
                at: now_secs(),
                action,
                pane: pane.to_string(),
                pane_name: name.clone().or_else(|| title.clone()),
                agent,
                harness,
                conversation,
                file: None,
            };
            Some((space.pane_project(pane), event))
        })
    }

    /// Log that the agent in `pane` made `artifact` (scope `scope`) in the space whose directory
    /// is `cwd`. A failure is logged and dropped: the artifact is made either way.
    pub(crate) fn artifact_made_by(&self, pane: &str, scope: ArtifactScope, cwd: &str, artifact: &str) {
        let Some((_, event)) = self.author(pane, ArtifactAction::Made) else {
            tracing::info!(%pane, %artifact, "artifact made from a pane no space holds; no maker logged");
            return;
        };
        if let Err(e) = append(&log_file(scope, cwd, &self.machine_file), artifact, event) {
            tracing::warn!(%artifact, error = %e, "artifact maker not logged");
        }
    }

    /// The agent in `pane`, working in `cwd`, finished writing `path`: when that lies in the
    /// folder of an artifact its space can show, log the change against it.
    pub(crate) fn artifact_written_by(&self, pane: &str, cwd: &str, path: &str) {
        let started = std::time::Instant::now();
        let path = Path::new(cwd).join(path);
        // The folder an artifact lists is its real one, links followed, so the file's is too.
        let Some(real) = path
            .parent()
            .and_then(|d| d.canonicalize().ok())
            .and_then(|d| Some(d.join(path.file_name()?)))
        else {
            return;
        };
        let Some((space_cwd, mut event)) = self.author(pane, ArtifactAction::Changed) else {
            return;
        };
        let Some((scope, artifact, file)) = self.artifact_owning(&space_cwd, &real) else {
            return;
        };
        event.file = Some(file);
        let file = event.file.clone();
        if let Err(e) = append(&log_file(scope, &space_cwd, &self.machine_file), &artifact, event) {
            tracing::warn!(%artifact, error = %e, "artifact change not logged");
        }
        tracing::debug!(%pane, %artifact, ?file, us = started.elapsed().as_micros(), "artifact change logged");
    }

    /// Log that the entry `artifact` in registry `file` (a space's `wheel.toml`, or this
    /// machine's) was deleted, so a name made again starts a history of its own.
    pub(crate) fn artifact_removed(&self, file: &Path, artifact: &str) {
        let log = if file == self.machine_file {
            log_file(ArtifactScope::Machine, "", &self.machine_file)
        } else {
            let cwd = file.parent().map(|d| d.display().to_string()).unwrap_or_default();
            log_file(ArtifactScope::Project, &cwd, &self.machine_file)
        };
        // Nothing to start over from when the scope never logged anything.
        if !log.exists() {
            return;
        }
        let event = ArtifactEvent {
            at: now_secs(),
            action: ArtifactAction::Removed,
            pane: String::new(),
            pane_name: None,
            agent: None,
            harness: None,
            conversation: None,
            file: None,
        };
        if let Err(e) = append(&log, artifact, event) {
            tracing::warn!(%artifact, error = %e, "artifact removal not logged");
        }
    }

    /// What the log holds about `artifact` in `scope`, for a space whose directory is `cwd`.
    pub(crate) fn artifact_history(&self, scope: ArtifactScope, cwd: &str, artifact: &str) -> Vec<ArtifactEvent> {
        history(&log_file(scope, cwd, &self.machine_file), artifact)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(action: ArtifactAction, agent: &str) -> ArtifactEvent {
        ArtifactEvent {
            at: 1,
            action,
            pane: "p1".into(),
            pane_name: None,
            agent: Some(agent.into()),
            harness: None,
            conversation: None,
            file: None,
        }
    }

    #[test]
    fn history_is_one_artifacts_lines_since_it_was_last_made() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(LOG);
        append(&log, "a", event(ArtifactAction::Made, "w1")).unwrap();
        append(&log, "a", event(ArtifactAction::Changed, "w2")).unwrap();
        append(&log, "b", event(ArtifactAction::Made, "w3")).unwrap();
        std::fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"not json\n").unwrap();
        let agents = |name| history(&log, name).into_iter().map(|e| e.agent.unwrap()).collect::<Vec<_>>();
        assert_eq!(agents("a"), ["w1", "w2"]);
        assert_eq!(agents("b"), ["w3"]);
        append(&log, "a", event(ArtifactAction::Made, "w4")).unwrap();
        assert_eq!(agents("a"), ["w4"]);
        append(&log, "a", event(ArtifactAction::Removed, "-")).unwrap();
        assert!(agents("a").is_empty());
        assert!(history(&dir.path().join("none"), "a").is_empty());
    }
}
