//! The files a Files pane shows (ADR-0068): wheeld lists, watches, reads and writes them for the
//! client, and serves nothing whose real path, symlinks followed, lands outside the pane's folder.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use notify::{RecursiveMode, Watcher};
use tokio::sync::mpsc;
use wheel_proto::{Axis, Dir, FilesPath, FsEntry, FsKind, Node, PaneKind, PaneSite, ServerMsg};

use crate::dirs::expand_home;
use crate::server::{AppState, Listener};
use crate::spaces::space_find;

/// What a `files` pane opens, resolved: the real folder it may read and, for a one-file pane, the
/// real file in it.
pub(crate) fn resolve_target(target: &FilesPath, space_cwd: &str) -> Result<(String, Option<String>), String> {
    let (asked, want_dir) = match target {
        FilesPath::Dir(path) | FilesPath::Browse(path) => (path, true),
        FilesPath::File(path) => (path, false),
    };
    let expanded = expand_home(asked.trim());
    let joined = match Path::new(&expanded).is_absolute() {
        true => PathBuf::from(&expanded),
        false => Path::new(&expand_home(space_cwd)).join(&expanded),
    };
    let name = Path::new(asked.trim()).file_name().map_or_else(|| asked.trim().to_string(), |n| n.to_string_lossy().into_owned());
    let real = std::fs::canonicalize(&joined).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("No {} at {name}", if want_dir { "folder" } else { "file" }),
        _ => format!("{name}: {e}"),
    })?;
    let text = |p: &Path| p.to_string_lossy().into_owned();
    match (want_dir, real.is_dir()) {
        (true, true) => Ok((text(&real), None)),
        (true, false) => Err(format!("{name} is a file, not a folder")),
        (false, true) => Err(format!("{} is a folder; open it with dir", real.display())),
        (false, false) if real.is_file() => {
            let folder = real.parent().ok_or_else(|| format!("{} has no folder", real.display()))?;
            Ok((text(folder), Some(text(&real))))
        }
        (false, false) => Err(format!("{} is not a file", real.display())),
    }
}

/// Why a path under a pane's folder is refused, with the HTTP status that says it.
#[derive(Debug, PartialEq)]
pub(crate) struct Refused(pub StatusCode, pub String);

/// `rel`, a path relative to the real folder `root`, as a real path inside it. With `must_exist`
/// false the last component may be missing (a file about to be written), and its folder is what
/// must resolve inside `root`.
pub(crate) fn inside(root: &Path, rel: &str, must_exist: bool) -> Result<PathBuf, Refused> {
    let outside = || Refused(StatusCode::FORBIDDEN, format!("{rel} is outside the pane's folder"));
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err(outside());
    }
    let joined = root.join(rel_path);
    let real = match std::fs::canonicalize(&joined) {
        Ok(real) => real,
        Err(_) if !must_exist => {
            let name = match rel_path.components().next_back() {
                Some(Component::Normal(name)) => name.to_owned(),
                _ => return Err(outside()),
            };
            let folder = joined.parent().ok_or_else(outside)?;
            let folder = std::fs::canonicalize(folder)
                .map_err(|_| Refused(StatusCode::NOT_FOUND, format!("no folder for {rel}")))?;
            folder.join(name)
        }
        Err(_) => return Err(Refused(StatusCode::NOT_FOUND, format!("no file at {rel}"))),
    };
    match real.starts_with(root) {
        true => Ok(real),
        false => Err(outside()),
    }
}

/// The entries of `rel` under `root`, folders first, each group by name. An entry whose real path
/// leaves `root` (a symlink out of it) is left out.
pub(crate) fn list(root: &Path, rel: &str) -> Result<Vec<FsEntry>, String> {
    let folder = inside(root, rel, true).map_err(|Refused(_, why)| why)?;
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))? {
        let Ok(entry) = entry else { continue };
        let Ok(mut meta) = entry.metadata() else { continue };
        if meta.file_type().is_symlink() {
            let Ok(real) = std::fs::canonicalize(entry.path()) else { continue };
            if !real.starts_with(root) {
                continue;
            }
            let Ok(target) = std::fs::metadata(&real) else { continue };
            meta = target;
        }
        let kind = match (meta.is_dir(), meta.is_file()) {
            (true, _) => FsKind::Dir,
            (_, true) => FsKind::File,
            _ => FsKind::Other,
        };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);
        entries.push(FsEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            kind,
            size: meta.len(),
            modified,
        });
    }
    entries.sort_by(|a, b| (a.kind != FsKind::Dir, &a.name).cmp(&(b.kind != FsKind::Dir, &b.name)));
    Ok(entries)
}

/// Answer `fs_list`.
pub(crate) fn fs_list(state: &AppState, req: u64, pane: String, path: String) -> ServerMsg {
    let listed = state.files_root(&pane).and_then(|root| list(&root, &path));
    tracing::debug!(%pane, %path, ok = listed.is_ok(), "fs_list");
    let (entries, error) = match listed {
        Ok(entries) => (entries, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    ServerMsg::FsList { req, pane, path, entries, error }
}

/// Changes are read once they pause this long, so a save's remove and create arrive as one.
const WATCH_QUIET: Duration = Duration::from_millis(200);
/// The longest a folder that never pauses (a build) holds a change back.
const WATCH_MOST: Duration = Duration::from_secs(2);

/// The Files panes one connection watches (`fs_watch`), each a recursive watch of the folder the
/// pane had when asked, ending with the connection or when the pane stops showing that folder.
#[derive(Default)]
pub(crate) struct FsWatches {
    /// Each pane's folder, whether it shows one file, and its report, which owns the watch so the
    /// watch ends when it does.
    panes: HashMap<String, (Shown, tokio::task::JoinHandle<()>)>,
}

/// The Files panes one connection reported unsaved edits in (`panes_dirty`); wheeld holds no
/// editor text, so `pane_close` without `force` refuses these. The report ends with the connection.
pub(crate) struct DirtyPanes {
    state: Arc<AppState>,
    id: u64,
}

impl DirtyPanes {
    pub(crate) fn new(state: Arc<AppState>) -> Self {
        let id = state.next_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self { state, id }
    }

    pub(crate) fn set(&self, panes: Vec<String>) {
        let mut all = self.state.dirty_panes.lock().unwrap();
        if panes.is_empty() {
            all.remove(&self.id);
        } else {
            all.insert(self.id, panes.into_iter().collect());
        }
    }
}

impl Drop for DirtyPanes {
    fn drop(&mut self) {
        self.state.dirty_panes.lock().unwrap().remove(&self.id);
    }
}

impl AppState {
    /// `pane_close` for a request from a client: a pane some connection lists as holding unsaved
    /// edits is refused unless `force`.
    pub(crate) fn pane_close_held(&self, pane: &str, force: bool) -> Result<(), String> {
        if !force && self.dirty_panes.lock().unwrap().values().any(|panes| panes.contains(pane)) {
            return Err(format!("{pane} holds unsaved edits; close it with --force to drop them"));
        }
        self.pane_close(pane)
    }
}

/// The first pane right of `pane` in `tree` that `take` accepts, the nearest split first.
fn right_of(tree: &Node, pane: &str, take: &dyn Fn(&str, &PaneKind) -> bool) -> Option<String> {
    fn first(node: &Node, take: &dyn Fn(&str, &PaneKind) -> bool) -> Option<String> {
        match node {
            Node::Pane { id, kind, .. } => take(id, kind).then(|| id.clone()),
            Node::Split { a, b, .. } => first(a, take).or_else(|| first(b, take)),
        }
    }
    let Node::Split { axis, a, b, .. } = tree else { return None };
    if a.holds(pane) {
        right_of(a, pane, take).or_else(|| if *axis == Axis::Horizontal { first(b, take) } else { None })
    } else {
        right_of(b, pane, take)
    }
}

impl AppState {
    /// A clicked file link in `pane`: show `path` in a Files pane right of it, in the one-file
    /// pane already there unless that holds unsaved edits. What a Files pane cannot show (a
    /// folder, a missing file) opens in a browser pane instead. Returns the pane showing it, and the
    /// resolved file when that is a Files pane.
    pub(crate) async fn pane_open_file_link(&self, pane: &str, dir: Option<Dir>, site: Option<PaneSite>, path: &str) -> Result<(String, Option<String>), String> {
        let cwd = self.pane_dir(pane)?;
        let target = FilesPath::File(path.to_string());
        let Ok((root, file)) = resolve_target(&target, &cwd) else {
            let full = Path::new(&expand_home(&cwd)).join(expand_home(path.trim()));
            let url = wheel_proto::page_typed(&full.to_string_lossy(), "")?;
            return self.pane_open(pane, dir, site, Some(url), None, None, None).await.map(|new| (new, None));
        };
        let dirty: HashSet<String> = self.dirty_panes.lock().unwrap().values().flatten().cloned().collect();
        let held = {
            let spaces = self.spaces.lock().unwrap();
            let space = &spaces.spaces[spaces.holding(pane)?];
            let take = |id: &str, kind: &PaneKind| match kind {
                // A pane already on this file keeps its edits, so only another file needs it clean.
                PaneKind::Files { root: r, file: Some(f), free: false, .. } => (*r == root && Some(f) == file.as_ref()) || !dirty.contains(id),
                _ => false,
            };
            let found = space.trees().find_map(|tree| right_of(tree, pane, &take)).map(|id| {
                let same = matches!(space_find(space, &id), Some(PaneKind::Files { root: r, file: f, .. }) if *r == root && *f == file);
                (id, same)
            });
            found
        };
        let new = match held {
            Some((id, true)) => id,
            Some((id, false)) => self.pane_set_files(&id, &target_in(&cwd, path)).map(|_| id)?,
            None => self.pane_open(pane, dir, site, None, None, None, Some(target_in(&cwd, path))).await?,
        };
        Ok((new, file))
    }
}

/// `path` as a file target read from `cwd`, the chat's folder, not the folder of the pane it lands in.
fn target_in(cwd: &str, path: &str) -> FilesPath {
    FilesPath::File(Path::new(&expand_home(cwd)).join(expand_home(path.trim())).to_string_lossy().into_owned())
}

impl AppState {
    /// `fs_set_root`: Files pane `pane` shows folder `path` from now on. A pane some connection
    /// lists as holding unsaved edits keeps its root, because the open file may leave with it.
    pub(crate) fn fs_set_root(&self, pane: &str, path: &str) -> Result<(), String> {
        if !self.files_free(pane)? {
            return Err(format!("{pane}'s folder is fixed; open it with --browse to change it"));
        }
        if self.dirty_panes.lock().unwrap().values().any(|panes| panes.contains(pane)) {
            return Err(format!("{pane} holds unsaved edits; save or discard them first"));
        }
        self.pane_set_files(pane, &FilesPath::Browse(path.to_string()))?;
        tracing::info!(%pane, %path, "fs_set_root");
        Ok(())
    }
}

/// What a Files pane shows, as a watch compares it: its folder, and whether it is one file there.
type Shown = (PathBuf, bool);

impl Drop for FsWatches {
    fn drop(&mut self) {
        for (_, report) in self.panes.values() {
            report.abort();
        }
    }
}

impl FsWatches {
    /// Watch `pane`'s folder, sending `fs_changed` on `out` for each settled batch of changes. A
    /// one-file pane's folder is watched without its subfolders: `--file ~/.zshrc` must not
    /// watch the whole home folder.
    pub(crate) fn watch(&mut self, state: &AppState, pane: &str, out: &mpsc::Sender<ServerMsg>) -> Result<(), String> {
        let shown = state.files_shown(pane)?;
        self.panes.retain(|_, (_, report)| !report.is_finished());
        if self.panes.get(pane).is_some_and(|(watched, _)| *watched == shown) {
            return Ok(());
        }
        let (root, one_file) = shown.clone();
        let mode = if one_file { RecursiveMode::NonRecursive } else { RecursiveMode::Recursive };
        let (tx, rx) = mpsc::unbounded_channel::<PathBuf>();
        let mut watcher = crate::fswatch::watcher(move |event: notify::Result<notify::Event>| {
            if let Ok(event) = event {
                for path in event.paths {
                    let _ = tx.send(path);
                }
            }
        })
        .map_err(|e| format!("cannot watch {}: {e}", root.display()))?;
        watcher
            .watch(&root, mode)
            .map_err(|e| format!("cannot watch {}: {e}", root.display()))?;
        tracing::info!(%pane, root = %root.display(), one_file, "fs_watch");
        let report = tokio::spawn(report(rx, watcher, state.me.clone(), pane.to_string(), shown.clone(), out.clone()));
        // A watch of the pane's earlier folder ends here, with its report.
        if let Some((_, earlier)) = self.panes.insert(pane.to_string(), (shown, report)) {
            earlier.abort();
        }
        Ok(())
    }
}

/// Send `fs_changed` for each settled batch, until the watch is dropped or the pane no longer
/// shows what it showed (closed, another kind, another folder), checked on every layout change
/// and every batch. Returning drops `_watch`, ending the watch.
async fn report(
    mut rx: mpsc::UnboundedReceiver<PathBuf>,
    _watch: crate::fswatch::Handle,
    state: std::sync::Weak<AppState>,
    pane: String,
    shown: Shown,
    out: mpsc::Sender<ServerMsg>,
) {
    let root = shown.0.clone();
    let still = || state.upgrade().is_some_and(|s| s.files_shown(&pane).is_ok_and(|now| now == shown));
    let Some(mut layout) = state.upgrade().map(|s| s.global.subscribe()) else { return };
    loop {
        let first = tokio::select! {
            got = rx.recv() => match got {
                Some(first) => first,
                None => return,
            },
            heard = layout.recv() => match heard {
                Ok(ServerMsg::Spaces { .. }) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if still() {
                        continue;
                    }
                    tracing::info!(%pane, root = %root.display(), "fs_watch ends: the pane no longer shows this folder");
                    return;
                }
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
        };
        if !still() {
            tracing::info!(%pane, root = %root.display(), "fs_watch ends: the pane no longer shows this folder");
            return;
        }
        let mut batch: HashSet<PathBuf> = crate::fswatch::settle(&mut rx, WATCH_QUIET, WATCH_MOST).await.into_iter().collect();
        batch.insert(first);
        let mut paths: Vec<String> = batch
            .iter()
            .filter_map(|p| p.strip_prefix(&root).ok())
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        if paths.is_empty() {
            continue;
        }
        paths.sort();
        if out.send(ServerMsg::FsChanged { pane: pane.clone(), paths }).await.is_err() {
            return;
        }
    }
}

/// The pane's folder and the file `path` names in it, for `GET` and `PUT /file?pane=…`.
pub(crate) fn asked(state: &AppState, query: &HashMap<String, String>, must_exist: bool) -> Result<PathBuf, Refused> {
    let pane = query.get("pane").map(String::as_str).unwrap_or_default();
    let rel = query.get("path").map(String::as_str).unwrap_or_default();
    let root = state.files_root(pane).map_err(|e| Refused(StatusCode::NOT_FOUND, e))?;
    let file = inside(&root, rel, must_exist)?;
    if file.is_dir() {
        return Err(Refused(StatusCode::BAD_REQUEST, format!("{rel} is a folder")));
    }
    Ok(file)
}

/// wheeld's own writes, one at a time, so a version check and the write it guards are not split by
/// another save.
static WRITING: Mutex<()> = Mutex::new(());

/// `PUT /file?pane=…&path=…`: write the body as the whole file. `If-Match` must name the version
/// the writer read (412 when the file moved on since); with no `If-Match` only a file that does not
/// exist yet is written (428 otherwise). Replies with the new version as `ETag`.
pub(crate) async fn put_file(
    State(state): State<Arc<AppState>>,
    axum::Extension(listener): axum::Extension<Listener>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(status) = state.admit("file", &headers, crate::uploads::bearer(&headers), listener) {
        return status.into_response();
    }
    // With no pane, an existing file anywhere: a copy opened in another app is saved back.
    let file = match if query.contains_key("pane") { asked(&state, &query, false) } else { any_existing(&query) } {
        Ok(file) => file,
        Err(Refused(status, why)) => {
            tracing::info!(query = ?query, status = status.as_u16(), %why, "files pane write refused");
            return (status, why).into_response();
        }
    };
    let if_match = headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok()).map(|v| v.trim().to_owned());
    let written = tokio::task::spawn_blocking(move || write(&file, if_match.as_deref(), &body))
        .await
        .unwrap_or_else(|e| Err((StatusCode::INTERNAL_SERVER_ERROR, format!("write failed: {e}"))));
    match written {
        Ok((status, tag)) => (status, [(header::ETAG, tag)]).into_response(),
        Err((status, why)) => {
            tracing::info!(query = ?query, status = status.as_u16(), %why, "files pane write refused");
            (status, why).into_response()
        }
    }
}

/// `PUT /file?path=…`'s file: an absolute path (`~/` is this machine's home) to a file that exists.
fn any_existing(query: &HashMap<String, String>) -> Result<PathBuf, Refused> {
    let path = expand_home(query.get("path").map(String::as_str).unwrap_or_default());
    if !Path::new(&path).is_absolute() {
        return Err(Refused(StatusCode::BAD_REQUEST, format!("{path} is not an absolute path")));
    }
    crate::files::any_file(&path, None).map_err(|(status, why)| Refused(status, why))
}

/// Write `body` to `file` when `if_match` allows it: through a temporary file beside it and a
/// rename, so a reader never sees half a file, keeping the old file's permissions.
fn write(file: &Path, if_match: Option<&str>, body: &[u8]) -> Result<(StatusCode, HeaderValue), (StatusCode, String)> {
    let _one = WRITING.lock().unwrap();
    let now = std::fs::metadata(file).ok();
    match (if_match, &now) {
        (None, Some(_)) => {
            return Err((StatusCode::PRECONDITION_REQUIRED, "the file exists: send If-Match with the version you read".into()))
        }
        (Some(_), None) => return Err((StatusCode::PRECONDITION_FAILED, "the file is gone".into())),
        (Some(asked), Some(meta)) if asked != "*" && crate::web::etag(meta).to_str().ok() != Some(asked) => {
            return Err((StatusCode::PRECONDITION_FAILED, "the file changed since that version".into()))
        }
        _ => {}
    }
    let fail = |e: std::io::Error| (StatusCode::INTERNAL_SERVER_ERROR, format!("{}: {e}", file.display()));
    let folder = file.parent().ok_or_else(|| (StatusCode::BAD_REQUEST, "no folder".into()))?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = folder.join(format!(".wheel-save-{}-{n}", std::process::id()));
    let saved = (|| {
        let mut out = std::fs::File::create_new(&temp)?;
        out.write_all(body)?;
        out.sync_all()?;
        if let Some(meta) = &now {
            out.set_permissions(meta.permissions())?;
        }
        std::fs::rename(&temp, file)
    })();
    if let Err(e) = saved {
        let _ = std::fs::remove_file(&temp);
        return Err(fail(e));
    }
    let meta = std::fs::metadata(file).map_err(fail)?;
    tracing::info!(file = %file.display(), bytes = body.len(), "files pane write");
    let status = if now.is_some() { StatusCode::OK } else { StatusCode::CREATED };
    Ok((status, crate::web::etag(&meta)))
}

impl AppState {
    /// The real folder of Files pane `pane`.
    pub(crate) fn files_root(&self, pane: &str) -> Result<PathBuf, String> {
        self.files_shown(pane).map(|(root, _)| root)
    }

    /// Whether Files pane `pane` may change its folder.
    fn files_free(&self, pane: &str) -> Result<bool, String> {
        let spaces = self.spaces.lock().unwrap();
        let space = &spaces.spaces[spaces.holding(pane)?];
        match space_find(space, pane) {
            Some(PaneKind::Files { free, .. }) => Ok(*free),
            _ => Err(format!("pane {pane} is not a files pane")),
        }
    }

    /// The real folder of Files pane `pane`, and whether the pane shows one file in it.
    fn files_shown(&self, pane: &str) -> Result<Shown, String> {
        let spaces = self.spaces.lock().unwrap();
        let space = &spaces.spaces[spaces.holding(pane)?];
        match space_find(space, pane) {
            Some(PaneKind::Files { root, file, .. }) => Ok((PathBuf::from(root), file.is_some())),
            _ => Err(format!("pane {pane} is not a files pane")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_refused_when_it_or_a_symlink_in_it_leaves_the_folder() {
        let dir = crate::test_support::scratch();
        let base = dir.canonicalize().unwrap();
        let root = base.join("root");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/a.txt"), "a").unwrap();
        std::fs::write(base.join("secret"), "s").unwrap();
        std::os::unix::fs::symlink(base.join("secret"), root.join("out")).unwrap();
        std::os::unix::fs::symlink(root.join("sub/a.txt"), root.join("in")).unwrap();
        assert_eq!(inside(&root, "sub/a.txt", true).unwrap(), root.join("sub/a.txt"));
        assert_eq!(inside(&root, "in", true).unwrap(), root.join("sub/a.txt"));
        let status = |rel: &str, exist: bool| inside(&root, rel, exist).unwrap_err().0;
        assert_eq!(status("../secret", true), StatusCode::FORBIDDEN);
        assert_eq!(status("out", true), StatusCode::FORBIDDEN);
        assert_eq!(status("/etc/hosts", true), StatusCode::FORBIDDEN);
        assert_eq!(status("../new.txt", false), StatusCode::FORBIDDEN);
        assert_eq!(inside(&root, "sub/new.txt", false).unwrap(), root.join("sub/new.txt"));
        let names: Vec<String> = list(&root, "").unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["sub", "in"], "folders first; the symlink out is left out");
    }

    #[test]
    fn a_write_needs_the_version_it_read() {
        let dir = crate::test_support::scratch();
        let file = dir.canonicalize().unwrap().join("a.txt");
        assert_eq!(write(&file, None, b"one").unwrap().0, StatusCode::CREATED);
        assert_eq!(write(&file, None, b"two").unwrap_err().0, StatusCode::PRECONDITION_REQUIRED);
        let tag = crate::web::etag(&std::fs::metadata(&file).unwrap());
        let (status, new) = write(&file, tag.to_str().ok(), b"two").unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "two");
        assert_eq!(write(&file, tag.to_str().ok(), b"three").unwrap_err().0, StatusCode::PRECONDITION_FAILED);
        assert!(write(&file, new.to_str().ok(), b"three").is_ok());
    }

    #[test]
    fn a_file_link_reuses_only_a_pane_right_of_the_chat() {
        let leaf = |id: &str| Node::Pane { id: id.into(), status: None, work: None, name: None, title: None, quiet: false, pinned: false, cwd: None, kind: PaneKind::empty() };
        let split = |axis, a, b| Node::Split { id: "x".into(), axis, ratio: 0.5, placed: false, a: Box::new(a), b: Box::new(b) };
        // [ left | [ [chat / below] | [browser / viewer] ] ]
        let tree = split(Axis::Horizontal, leaf("left"), split(Axis::Horizontal,
            split(Axis::Vertical, leaf("chat"), leaf("below")),
            split(Axis::Vertical, leaf("browser"), leaf("viewer"))));
        let only = |want: &'static str| move |id: &str, _: &PaneKind| id == want;
        assert_eq!(right_of(&tree, "chat", &only("viewer")).as_deref(), Some("viewer"));
        assert_eq!(right_of(&tree, "chat", &only("left")), None);
        assert_eq!(right_of(&tree, "chat", &only("below")), None);
    }
}
