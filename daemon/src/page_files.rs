//! The files any page may link under `.wheel/` (ADR-0080): the stylesheet, the page scripts and
//! the behaviour script, served from one folder beside the machine `wheel.toml`, so an edit there
//! reaches every page with no build and no restart. A pane that fetched a file is remembered and
//! reloaded when that file changes.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use notify::{EventKind, RecursiveMode, Watcher};
use wheel_proto::ServerMsg;

use crate::server::AppState;

/// What wheeld writes into the folder.
const BUILT_IN: [(&str, &str); 7] = [
    ("wheel.css", include_str!("wheel.css")),
    ("client.js", include_str!("page_client.js")),
    ("lightbox.js", include_str!("page_lightbox.js")),
    ("links.js", include_str!("page_links.js")),
    ("prompt.js", include_str!("page_prompt.js")),
    ("app.js", include_str!("page_app.js")),
    ("stream.js", include_str!("page_stream.js")),
];

/// The folder's name, beside the machine `wheel.toml`.
const FOLDER: &str = "page-files";
/// Where `update` keeps what it wrote over, inside the folder; a page cannot reach into it.
const REPLACED: &str = "replaced";
/// Which panes fetched which file, in the instance directory, so a wheeld that re-executed still
/// knows which open pages to reload.
const LINKS: &str = "page-links.json";

/// Which files each pane's page fetched.
pub(crate) type PageLinks = BTreeMap<String, BTreeSet<String>>;

/// Write each built-in file that is not there. A file that exists is never touched.
fn seed(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for (name, body) in BUILT_IN {
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(body.as_bytes())?;
                tracing::info!(path = %path.display(), bytes = body.len(), "page file written");
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The built-in files whose copy in `dir` is missing or says something else.
fn differing(dir: &Path) -> Vec<&'static str> {
    BUILT_IN
        .iter()
        .filter(|(name, body)| std::fs::read(dir.join(name)).ok().as_deref() != Some(body.as_bytes()))
        .map(|(name, _)| *name)
        .collect()
}

/// The file `dir` holds under `name`. A symlink is followed wherever it leads: a person may keep
/// their own copy elsewhere, and only they make entries in this folder. The page chooses `name`, so
/// it is one plain file name.
fn entry(dir: &Path, name: &str) -> Option<PathBuf> {
    (!name.contains('/') && !name.starts_with('.')).then(|| dir.join(name)).filter(|p| p.is_file())
}

/// The folders outside `dir` that its symlinks lead into, watched so an edit to a linked file is seen.
fn link_folders(dir: &Path) -> BTreeSet<PathBuf> {
    let real = dir.canonicalize().ok();
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let to = std::fs::read_link(e.path()).ok()?;
            let target = e.path().canonicalize().unwrap_or_else(|_| dir.join(to));
            target.parent().map(Path::to_path_buf)
        })
        .filter(|folder| Some(folder) != real.as_ref())
        .collect()
}

/// Watch `dir` and the folders its symlinks lead into, in place of what `linked` held: a folder
/// replaced by another leaves the old watch behind.
fn rewatch(watcher: &mut crate::fswatch::Handle, dir: &Path, linked: &mut BTreeSet<PathBuf>) {
    for folder in std::iter::once(dir).chain(linked.iter().map(PathBuf::as_path)) {
        let _ = watcher.unwatch(folder);
    }
    *linked = link_folders(dir);
    for folder in std::iter::once(dir).chain(linked.iter().map(PathBuf::as_path)) {
        if let Err(e) = crate::fswatch::watch_folder(watcher, folder, RecursiveMode::NonRecursive) {
            tracing::warn!(folder = %folder.display(), error = %e, "cannot watch the page files; an edit will not reload pages");
        }
    }
}

/// What each file a page can fetch from `dir` holds now.
fn snapshot(dir: &Path) -> BTreeMap<String, [u8; 32]> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let digest = crate::web::digest(&self::entry(dir, &name)?)?;
            Some((name, digest))
        })
        .collect()
}

fn content_type(name: &str) -> &'static str {
    match Path::new(name).extension().and_then(|e| e.to_str()) {
        Some("css") => "text/css",
        Some("js" | "mjs") => "text/javascript",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

impl AppState {
    pub(crate) fn page_files_dir(&self) -> PathBuf {
        self.machine_file.with_file_name(FOLDER)
    }

    /// Answer a page's request for `.wheel/<name>` with that file of the folder, and remember that
    /// `pane` links it. The caller has already decided the request may be answered.
    pub(crate) fn page_file_response(&self, pane: &str, name: &str) -> Response {
        let dir = self.page_files_dir();
        // A built-in file the folder lacks (just deleted, or a link to nothing) is answered from
        // the built-in copy, so a page never gets a 404 for it.
        let found = match entry(&dir, name) {
            Some(path) => std::fs::read(path).ok(),
            None => BUILT_IN.iter().find(|(n, _)| *n == name).map(|(_, body)| body.as_bytes().to_vec()),
        };
        let Some(body) = found else {
            tracing::warn!(%pane, %name, folder = %dir.display(), "page file not found");
            return (StatusCode::NOT_FOUND, format!("no {name} in {}", dir.display())).into_response();
        };
        {
            let mut links = self.page_links.lock().unwrap();
            if links.entry(pane.to_string()).or_default().insert(name.to_string()) {
                self.save_page_links(&links);
            }
        }
        (
            [
                (header::CONTENT_TYPE, HeaderValue::from_static(content_type(name))),
                (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            ],
            body,
        )
            .into_response()
    }

    /// Forget what pane `pane`'s page linked: the pane shows something else now, or is gone.
    pub(crate) fn forget_page_links(&self, pane: &str) {
        let mut links = self.page_links.lock().unwrap();
        if links.remove(pane).is_some() {
            self.save_page_links(&links);
        }
    }

    fn save_page_links(&self, links: &PageLinks) {
        let path = self.instance_dir.join(LINKS);
        let saved = serde_json::to_vec(links)
            .map_err(std::io::Error::other)
            .and_then(|bytes| std::fs::write(&path, bytes));
        if let Err(e) = saved {
            tracing::warn!(path = %path.display(), error = %e, "could not save which panes link which page file");
        }
    }

    /// Make the folder if it is missing, read back which panes link what, and reload those panes
    /// when a file changes. Call once, from inside the tokio runtime.
    pub(crate) fn sync_page_files(self: &Arc<Self>) {
        let dir = self.page_files_dir();
        if let Err(e) = seed(&dir) {
            tracing::warn!(folder = %dir.display(), error = %e, "could not write the page files");
        }
        tracing::info!(folder = %dir.display(), differing = ?differing(&dir), "page files");
        match std::fs::read(self.instance_dir.join(LINKS)).map(|b| serde_json::from_slice::<PageLinks>(&b)) {
            Ok(Ok(saved)) => self.page_links.lock().unwrap().extend(saved),
            Ok(Err(e)) => tracing::warn!(error = %e, "{LINKS} did not parse; pages open now reload after their next load"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!(error = %e, "could not read {LINKS}"),
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let watcher = crate::fswatch::watcher(move |event: notify::Result<notify::Event>| {
            if event.is_ok_and(|e| !matches!(e.kind, EventKind::Access(_))) {
                let _ = tx.send(());
            }
        });
        let mut watcher = match watcher {
            Ok(watcher) => watcher,
            Err(e) => {
                tracing::warn!(folder = %dir.display(), error = %e, "cannot watch the page files; an edit will not reload pages");
                return;
            }
        };
        let mut linked = BTreeSet::new();
        rewatch(&mut watcher, &dir, &mut linked);
        let mut held = snapshot(&dir);
        let state = self.me.clone();
        tokio::spawn(async move {
            while rx.recv().await.is_some() {
                crate::fswatch::settle(&mut rx, crate::web::DEBOUNCE, crate::web::SETTLE_MOST).await;
                let Some(state) = state.upgrade() else { return };
                // Writes back only what is missing.
                if let Err(e) = seed(&dir) {
                    tracing::warn!(folder = %dir.display(), error = %e, "could not write the page files back");
                }
                rewatch(&mut watcher, &dir, &mut linked);
                let now = snapshot(&dir);
                let changed: BTreeSet<&String> = held
                    .keys()
                    .chain(now.keys())
                    .filter(|name| held.get(*name) != now.get(*name))
                    .collect();
                if !changed.is_empty() {
                    state.reload_linkers(&changed);
                }
                held = now;
            }
        });
    }

    fn reload_linkers(&self, changed: &BTreeSet<&String>) {
        let links = self.page_links.lock().unwrap();
        for (pane, names) in links.iter() {
            if let Some(file) = names.iter().find(|n| changed.contains(n)) {
                tracing::info!(%pane, %file, "pane reload: a page file changed");
                let _ = self.global.send(ServerMsg::PaneReload { pane: pane.clone() });
            }
        }
    }

    /// The folder and the files in it that differ from this wheeld's built-in copy. With
    /// `update`, those are written from the built-in copy, what each held kept under `replaced/`.
    pub(crate) fn page_files(&self, update: bool) -> Result<wheel_proto::PageFiles, String> {
        let dir = self.page_files_dir();
        let failed = |what: &str, path: &Path, e: std::io::Error| format!("{what} {}: {e}", path.display());
        if !update {
            seed(&dir).map_err(|e| failed("write", &dir, e))?;
        }
        let differs = differing(&dir);
        let mut replaced = None;
        if update {
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis());
            let keep = dir.join(REPLACED).join(at.to_string());
            std::fs::create_dir_all(&dir).map_err(|e| failed("make", &dir, e))?;
            for (name, body) in BUILT_IN.iter().filter(|(name, _)| differs.contains(name)) {
                let path = dir.join(name);
                if path.exists() {
                    std::fs::create_dir_all(&keep).map_err(|e| failed("make", &keep, e))?;
                    std::fs::copy(&path, keep.join(name)).map_err(|e| failed("keep", &path, e))?;
                    replaced = Some(keep.display().to_string());
                }
                // The new copy replaces a link; what it led to is the person's and stays.
                if path.is_symlink() {
                    std::fs::remove_file(&path).map_err(|e| failed("unlink", &path, e))?;
                }
                std::fs::write(&path, body).map_err(|e| failed("write", &path, e))?;
                tracing::info!(path = %path.display(), "page file updated to the built-in copy");
            }
        }
        Ok(wheel_proto::PageFiles {
            dir: dir.display().to_string(),
            files: differs.into_iter().map(str::to_string).collect(),
            replaced,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeding_writes_what_is_missing_and_never_writes_over_a_file() {
        let dir = std::env::temp_dir().join(format!("wheel-page-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        seed(&dir).unwrap();
        assert!(differing(&dir).is_empty());
        std::fs::write(dir.join("wheel.css"), "mine").unwrap();
        std::fs::remove_file(dir.join("app.js")).unwrap();
        seed(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("wheel.css")).unwrap(), "mine");
        assert_eq!(differing(&dir), ["wheel.css"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
