//! Window modes a plugin adds (`[[mode]]` in this machine's `wheel.toml` and the space's, merged by
//! `id` as `[[title.button]]` is): an entry with a new id adds a mode whose body shows an artifact,
//! an entry with a built-in mode's id hides or shows that mode. wheeld parses and merges the
//! entries, tells every client when a space's list changes (the title-button loop's pass), and keeps
//! the page each plugin mode shows. The client draws the menu and the page.

use std::path::Path;

use wheel_proto::{ArtifactRef, ModeInfo, SettingOrigin};

use crate::server::AppState;
use crate::settings::FILE;

/// The modes every client has, which an entry can only hide. `spaces` is what a window falls back
/// to, so it never hides.
pub(crate) const BUILT_IN: [&str; 3] = ["spaces", "agents", "orchestrator"];

#[derive(serde::Deserialize)]
struct Raw {
    id: Option<String>,
    #[serde(default)]
    hidden: bool,
    label: Option<String>,
    icon: Option<String>,
    artifact: Option<String>,
}

fn text(value: Option<String>) -> Option<String> {
    value.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The `[[mode]]` entries of one `wheel.toml`, in file order. A missing file or one that is not TOML
/// sets none. An entry is skipped and logged when it has no id, repeats an id of the same file,
/// hides `spaces`, or adds a mode without a label, an icon and an artifact.
pub(crate) fn read(path: &Path, origin: SettingOrigin) -> Vec<ModeInfo> {
    let Ok(file) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    // A file that is not TOML is logged by the title-button reader of the same pass.
    let Ok(table) = toml::from_str::<toml::Table>(&file) else {
        return Vec::new();
    };
    let Some(list) = table.get("mode").and_then(|m| m.as_array()) else {
        return Vec::new();
    };
    let mut out: Vec<ModeInfo> = Vec::new();
    for value in list {
        let raw: Raw = match value.clone().try_into() {
            Ok(raw) => raw,
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "a [[mode]] entry has a field of the wrong type; it is skipped");
                continue;
            }
        };
        let Some(id) = text(raw.id) else {
            tracing::warn!(path = %path.display(), "a [[mode]] entry has no id; it is skipped");
            continue;
        };
        if out.iter().any(|m| m.id == id) {
            tracing::warn!(path = %path.display(), %id, "two [[mode]] entries in one file share an id; the second is skipped");
            continue;
        }
        let built_in = BUILT_IN.contains(&id.as_str());
        if id == "spaces" && raw.hidden {
            tracing::warn!(path = %path.display(), "the spaces mode cannot be hidden; the entry is skipped");
            continue;
        }
        let (label, icon, artifact) = (text(raw.label), text(raw.icon), text(raw.artifact));
        if !built_in && !raw.hidden && (label.is_none() || icon.is_none() || artifact.is_none()) {
            tracing::warn!(path = %path.display(), %id, "a [[mode]] entry that adds a mode needs a label, an icon and an artifact; it is skipped");
            continue;
        }
        out.push(ModeInfo {
            id,
            hidden: raw.hidden,
            // A built-in mode keeps its own label, icon and body.
            label: if built_in { String::new() } else { label.unwrap_or_default() },
            icon: if built_in { String::new() } else { icon.unwrap_or_default() },
            artifact: if built_in { None } else { artifact },
            origin,
        });
    }
    out
}

/// The machine's entries, then the project's: one whose id the machine already has replaces it
/// where it stood, any other is added at the end.
pub(crate) fn merge(machine: Vec<ModeInfo>, project: Vec<ModeInfo>) -> Vec<ModeInfo> {
    let mut out = machine;
    for entry in project {
        match out.iter().position(|m| m.id == entry.id) {
            Some(at) => out[at] = entry,
            None => out.push(entry),
        }
    }
    out
}

/// The merged entries for the space whose directory is `cwd`.
pub(crate) fn resolve(machine_file: &Path, cwd: &str) -> Vec<ModeInfo> {
    merge(read(machine_file, SettingOrigin::Machine), read(&Path::new(cwd).join(FILE), SettingOrigin::Project))
}

/// The page a plugin mode shows: the artifact, its space's directory, and the space and mode it
/// belongs to.
pub(crate) struct ModePage {
    pub artifact: ArtifactRef,
    pub cwd: String,
    pub space: String,
    pub mode: String,
    /// When the page was made: a pass of the loop drops only pages older than its read.
    pub made: std::time::Instant,
}

impl AppState {
    /// The page plugin mode `mode` of `space` shows (`mode_page`): the entry's artifact resolved in
    /// the space, project then machine, kept and served as a plugin pane's embed is. The same space
    /// and mode keep their page while the entry names the same artifact; a page for another
    /// artifact of the mode ends.
    pub(crate) fn mode_page(&self, space: &str, mode: &str) -> Result<(ArtifactRef, String), String> {
        let Some((space_id, cwd)) = self.settings_space(Some(space))? else {
            return Err(format!("no space {space}"));
        };
        if BUILT_IN.contains(&mode) {
            return Err(format!("{mode} is a built-in mode; it shows no artifact"));
        }
        let entry = resolve(&self.machine_file(), &cwd)
            .into_iter()
            .find(|m| m.id == mode && !m.hidden)
            .ok_or_else(|| format!("space {space_id} has no mode {mode}"))?;
        let name = entry.artifact.ok_or_else(|| format!("mode {mode} names no artifact"))?;
        let artifact = self.artifact_ref(None, &name, &cwd)?;
        let (id, fresh, stale) = {
            let mut pages = self.mode_pages.lock().unwrap();
            let stale: Vec<String> = pages
                .iter()
                .filter(|(_, p)| p.space == space_id && p.mode == mode && (p.artifact != artifact || p.cwd != cwd))
                .map(|(id, _)| id.clone())
                .collect();
            for id in &stale {
                pages.remove(id);
            }
            match pages.iter().find(|(_, p)| p.space == space_id && p.mode == mode) {
                Some((id, _)) => (id.clone(), false, stale),
                None => {
                    let id = self.new_id('m');
                    pages.insert(id.clone(), ModePage { artifact: artifact.clone(), cwd: cwd.clone(), space: space_id.clone(), mode: mode.to_string(), made: std::time::Instant::now() });
                    (id, true, stale)
                }
            }
        };
        for old in stale {
            tracing::info!(space = %space_id, %mode, page = %old, "mode page dropped");
            self.drop_artifact(&old);
        }
        if fresh {
            tracing::info!(space = %space_id, %mode, page = %id, scope = artifact.scope().name(), name = artifact.name(), "mode page opened");
            self.show_artifact(&id, &artifact, &cwd);
        }
        Ok((artifact, id))
    }

    /// End the pages of plugin modes whose space is not in `modes` (each live space's merged
    /// entries), or whose space no longer lists the mode with that artifact.
    /// A page made at or after `read` (when the pass began reading the files) is left for the next
    /// pass, since `modes` may predate its entry.
    pub(crate) fn drop_mode_pages(&self, modes: &[(String, Vec<ModeInfo>)], read: std::time::Instant) {
        let dropped: Vec<String> = {
            let mut pages = self.mode_pages.lock().unwrap();
            let gone: Vec<String> = pages
                .iter()
                .filter(|(_, p)| {
                    p.made < read
                        && !modes.iter().any(|(space, list)| {
                        *space == p.space
                            && list.iter().any(|m| m.id == p.mode && !m.hidden && m.artifact.as_deref() == Some(p.artifact.name()))
                    })
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in &gone {
                pages.remove(id);
            }
            gone
        };
        for id in dropped {
            tracing::info!(page = %id, "mode page dropped");
            self.drop_artifact(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes(toml: &str, origin: SettingOrigin) -> Vec<ModeInfo> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wheel.toml");
        std::fs::write(&path, toml).unwrap();
        read(&path, origin)
    }

    #[test]
    fn an_entry_adds_a_mode_or_hides_a_built_in() {
        let got = modes(
            r#"
[[mode]]
id = "review"
label = "Review"
icon = "checklist"
artifact = "review-board"

[[mode]]
id = "orchestrator"
hidden = true
label = "ignored"

[[mode]]
id = "spaces"
hidden = true

[[mode]]
id = "half"
label = "Half"

[[mode]]
id = "review"
label = "Again"
icon = "x"
artifact = "y"
"#,
            SettingOrigin::Machine,
        );
        let ids: Vec<&str> = got.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["review", "orchestrator"], "spaces never hides; a new mode needs label, icon and artifact; a repeated id is skipped");
        assert_eq!(got[0].artifact.as_deref(), Some("review-board"));
        assert_eq!((got[1].hidden, got[1].label.as_str(), got[1].artifact.as_ref()), (true, "", None));
    }

    #[test]
    fn the_project_replaces_the_machine_by_id() {
        let machine = modes("[[mode]]\nid = \"a\"\nlabel = \"A\"\nicon = \"i\"\nartifact = \"x\"\n[[mode]]\nid = \"b\"\nlabel = \"B\"\nicon = \"i\"\nartifact = \"y\"\n", SettingOrigin::Machine);
        let project = modes("[[mode]]\nid = \"a\"\nhidden = true\n[[mode]]\nid = \"c\"\nlabel = \"C\"\nicon = \"i\"\nartifact = \"z\"\n", SettingOrigin::Project);
        let got = merge(machine, project);
        let seen: Vec<(&str, bool, SettingOrigin)> = got.iter().map(|m| (m.id.as_str(), m.hidden, m.origin)).collect();
        assert_eq!(seen, [("a", true, SettingOrigin::Project), ("b", false, SettingOrigin::Machine), ("c", false, SettingOrigin::Project)]);
    }
}
