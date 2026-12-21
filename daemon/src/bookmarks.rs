//! Browser bookmarks: `[[bookmarks]]` entries (`title`, `url`) in this machine's `wheel.toml` and
//! the pane's project's, machine first, a project entry replacing a machine entry with the same
//! `url`. wheeld reads both files on every request, so an edit shows at the next listing.
use std::path::Path;

use serde::Deserialize;
use wheel_proto::{BookmarkInfo, SettingOrigin};

use crate::server::AppState;

#[derive(Deserialize)]
struct Raw {
    title: Option<String>,
    url: Option<String>,
}

/// The `[[bookmarks]]` entries of one `wheel.toml`, in file order. A missing file sets none; one
/// that is not TOML sets none and is logged; an entry with no `url` is skipped and logged, and one
/// with no `title` is shown by its `url`.
pub(crate) fn read(path: &Path, origin: SettingOrigin) -> Vec<BookmarkInfo> {
    let Ok(file) = std::fs::read_to_string(path) else { return vec![] };
    parse(&file, origin, &path.display().to_string())
}

fn parse(file: &str, origin: SettingOrigin, name: &str) -> Vec<BookmarkInfo> {
    let table: toml::Table = match toml::from_str(file) {
        Ok(table) => table,
        Err(e) => {
            tracing::warn!(path = name, error = %e, "a wheel.toml is not valid TOML; it names no bookmarks");
            return vec![];
        }
    };
    let Some(entries) = table.get("bookmarks").and_then(|v| v.as_array()) else { return vec![] };
    entries
        .iter()
        .filter_map(|entry| {
            let raw: Raw = match entry.clone().try_into() {
                Ok(raw) => raw,
                Err(e) => {
                    tracing::warn!(path = name, error = %e, "a [[bookmarks]] entry is skipped");
                    return None;
                }
            };
            let Some(url) = raw.url.map(|u| u.trim().to_owned()).filter(|u| !u.is_empty()) else {
                tracing::warn!(path = name, "a [[bookmarks]] entry with no url is skipped");
                return None;
            };
            let title = raw.title.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).unwrap_or_else(|| url.clone());
            Some(BookmarkInfo { title, url, origin })
        })
        .collect()
}

/// The machine's bookmarks then the project's; a project entry replaces the machine entry that has
/// its `url`, in the machine entry's place.
pub(crate) fn merge(machine: Vec<BookmarkInfo>, project: Vec<BookmarkInfo>) -> Vec<BookmarkInfo> {
    let mut out = machine;
    for entry in project {
        match out.iter_mut().find(|b| b.url == entry.url) {
            Some(slot) => *slot = entry,
            None => out.push(entry),
        }
    }
    out
}

impl AppState {
    /// The bookmarks for browser pane `pane`: this machine's file, then its project's files,
    /// farthest first.
    pub(crate) fn bookmarks(&self, pane: &str) -> Result<Vec<BookmarkInfo>, String> {
        let project = self.pane_project(pane)?;
        let machine = read(&self.machine_file(), SettingOrigin::Machine);
        Ok(crate::spaces::project_files(&project)
            .iter()
            .rev()
            .fold(machine, |out, file| merge(out, read(file, SettingOrigin::Project))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_bookmark_replaces_the_machines_with_the_same_url_and_the_rest_keep_their_order() {
        let machine = parse(
            "[[bookmarks]]\ntitle = \"Docs\"\nurl = \"https://a.test/\"\n[[bookmarks]]\nurl = \"https://b.test/\"\n[[bookmarks]]\ntitle = \"no url\"\n",
            SettingOrigin::Machine,
            "machine",
        );
        assert_eq!(machine.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(), ["Docs", "https://b.test/"]);
        let project = parse("[[bookmarks]]\ntitle = \"Project docs\"\nurl = \"https://a.test/\"\n[[bookmarks]]\ntitle = \"Own\"\nurl = \"https://c.test/\"\n", SettingOrigin::Project, "project");
        let merged = merge(machine, project);
        assert_eq!(merged.iter().map(|b| (b.title.as_str(), b.origin)).collect::<Vec<_>>(), [("Project docs", SettingOrigin::Project), ("https://b.test/", SettingOrigin::Machine), ("Own", SettingOrigin::Project)]);
        assert!(parse("not toml [", SettingOrigin::Machine, "bad").is_empty());
    }
}
