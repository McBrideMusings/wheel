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
use wheel_proto::{FilesPath, FsChange, FsChangedFile, FsEntry, FsKind, PaneKind, ServerMsg};

use crate::dirs::expand_home;
use crate::server::{AppState, Listener};

/// What a `files` pane opens, resolved: the real folder it may read and, for a one-file pane, the
/// real file in it.
pub(crate) fn resolve_target(target: &FilesPath, space_cwd: &str) -> Result<(String, Option<String>), String> {
    let (asked, want_dir) = match target {
        FilesPath::Dir(path) => (path, true),
        FilesPath::File(path) => (path, false),
    };
    let expanded = expand_home(asked.trim());
    let joined = match Path::new(&expanded).is_absolute() {
        true => PathBuf::from(&expanded),
        false => Path::new(&expand_home(space_cwd)).join(&expanded),
    };
    let real = std::fs::canonicalize(&joined).map_err(|e| format!("{}: {e}", joined.display()))?;
    let text = |p: &Path| p.to_string_lossy().into_owned();
    match (want_dir, real.is_dir()) {
        (true, true) => Ok((text(&real), None)),
        (true, false) => Err(format!("{} is not a folder", real.display())),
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

/// What git reports changed under `root`: whether `root` is in a repository, the branch checked
/// out, and each changed file relative to `root`, sorted by path.
pub(crate) async fn changes(root: &Path) -> Result<(bool, Option<String>, Vec<FsChangedFile>), String> {
    let git = |args: &'static [&'static str]| async move {
        tokio::process::Command::new("git")
            // Without it `git status` rewrites .git/index, which the pane's own watch reports as a change.
            .arg("--no-optional-locks")
            .arg("-C")
            .arg(root)
            .args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
    };
    let prefix = git(&["rev-parse", "--show-prefix"]).await.map_err(|e| format!("git: {e}"))?;
    if !prefix.status.success() {
        return Ok((false, None, Vec::new()));
    }
    // Porcelain paths are relative to the repository's top, which may sit above the pane's folder.
    let prefix = String::from_utf8_lossy(&prefix.stdout).trim_end_matches('\n').to_string();
    let branch = git(&["symbolic-ref", "--short", "-q", "HEAD"])
        .await
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|b| !b.is_empty());
    let status = git(&["status", "--porcelain=v1", "-z", "--untracked-files=all", "--", "."])
        .await
        .map_err(|e| format!("git status: {e}"))?;
    if !status.status.success() {
        return Err(format!("git status: {}", String::from_utf8_lossy(&status.stderr).trim()));
    }
    Ok((true, branch, parse_porcelain(&status.stdout, &prefix)))
}

/// `git status --porcelain=v1 -z` output as changed files, each path with `prefix` (the pane's
/// folder relative to the repository's top, ending in `/`, or empty) taken off.
fn parse_porcelain(out: &[u8], prefix: &str) -> Vec<FsChangedFile> {
    let mut files = Vec::new();
    let mut fields = out.split(|b| *b == 0);
    while let Some(field) = fields.next() {
        if field.len() < 4 {
            continue;
        }
        let (x, y) = (field[0], field[1]);
        let path = String::from_utf8_lossy(&field[3..]).into_owned();
        let change = match (x, y) {
            (b'?', b'?') => FsChange::Added,
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => FsChange::Conflicted,
            (b'R', _) | (b'C', _) => FsChange::Renamed,
            (b'A', _) => FsChange::Added,
            (b'D', _) | (_, b'D') => FsChange::Deleted,
            _ => FsChange::Modified,
        };
        // A rename or copy is followed by the path it came from.
        if matches!(x, b'R' | b'C') {
            fields.next();
        }
        let Some(path) = path.strip_prefix(prefix) else { continue };
        files.push(FsChangedFile { path: path.to_string(), change });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

/// Answer `fs_changes`.
pub(crate) async fn fs_changes(state: &AppState, req: u64, pane: String) -> ServerMsg {
    let found = match state.files_root(&pane) {
        Ok(root) => changes(&root).await,
        Err(e) => Err(e),
    };
    tracing::debug!(%pane, ok = found.is_ok(), files = found.as_ref().map(|f| f.2.len()).unwrap_or(0), "fs_changes");
    match found {
        Ok((repo, branch, files)) => ServerMsg::FsChanges { req, pane, repo, branch, files, error: None },
        Err(e) => ServerMsg::FsChanges { req, pane, repo: false, branch: None, files: Vec::new(), error: Some(e) },
    }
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
fn asked(state: &AppState, query: &HashMap<String, String>, must_exist: bool) -> Result<PathBuf, Refused> {
    let pane = query.get("pane").map(String::as_str).unwrap_or_default();
    let rel = query.get("path").map(String::as_str).unwrap_or_default();
    let root = state.files_root(pane).map_err(|e| Refused(StatusCode::NOT_FOUND, e))?;
    let file = inside(&root, rel, must_exist)?;
    if file.is_dir() {
        return Err(Refused(StatusCode::BAD_REQUEST, format!("{rel} is a folder")));
    }
    Ok(file)
}

/// `GET /file?pane=…&path=…`: any file under Files pane `pane`'s folder.
pub(crate) async fn get_file(
    state: &AppState,
    query: &HashMap<String, String>,
    headers: &HeaderMap,
    req: axum::extract::Request,
) -> Response {
    match asked(state, query, true) {
        Ok(file) => crate::web::serve_file("files pane", &file, headers, req).await,
        Err(Refused(status, why)) => {
            tracing::info!(query = ?query, status = status.as_u16(), %why, "files pane read refused");
            (status, why).into_response()
        }
    }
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
    let file = match asked(&state, &query, false) {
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

    /// The real folder of Files pane `pane`, and whether the pane shows one file in it.
    fn files_shown(&self, pane: &str) -> Result<Shown, String> {
        let spaces = self.spaces.lock().unwrap();
        let space = &spaces.spaces[spaces.holding(pane)?];
        match crate::spaces::space_find(space, pane) {
            Some(PaneKind::Files { root, file, .. }) => Ok((PathBuf::from(root), file.is_some())),
            _ => Err(format!("pane {pane} is not a files pane")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_reads_as_changes_under_the_pane_folder() {
        let short = parse_porcelain(b"R  b.c\0a.c\0 M x.rs\0", "");
        assert_eq!(short.len(), 2, "a short rename source is not read as the next entry: {short:?}");
        let out = b" M app/a.rs\0A  app/new.rs\0?? app/sub/u.txt\0R  app/b.rs\0app/old.rs\0 D app/gone.rs\0UU app/c.rs\0 M other/x.rs\0";
        let got: Vec<(String, FsChange)> = parse_porcelain(out, "app/").into_iter().map(|f| (f.path, f.change)).collect();
        let want = [
            ("a.rs", FsChange::Modified),
            ("b.rs", FsChange::Renamed),
            ("c.rs", FsChange::Conflicted),
            ("gone.rs", FsChange::Deleted),
            ("new.rs", FsChange::Added),
            ("sub/u.txt", FsChange::Added),
        ];
        assert_eq!(got, want.map(|(p, c)| (p.to_string(), c)));
    }

    #[tokio::test]
    async fn changes_lists_what_git_reports_under_a_subfolder() {
        let scratch = crate::test_support::scratch();
        let dir = scratch.canonicalize().unwrap();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .arg("-C").arg(&dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .status().unwrap().success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "work"]);
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("app/a.txt"), "one\n").unwrap();
        std::fs::write(dir.join("top.txt"), "one\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        std::fs::write(dir.join("app/a.txt"), "two\n").unwrap();
        std::fs::write(dir.join("app/b.txt"), "new\n").unwrap();
        std::fs::write(dir.join("top.txt"), "two\n").unwrap();
        let (repo, branch, files) = changes(&dir.join("app")).await.unwrap();
        assert!(repo);
        assert_eq!(branch.as_deref(), Some("work"));
        let got: Vec<(&str, FsChange)> = files.iter().map(|f| (f.path.as_str(), f.change)).collect();
        assert_eq!(got, [("a.txt", FsChange::Modified), ("b.txt", FsChange::Added)]);
        let outside = crate::test_support::scratch();
        assert_eq!(changes(&outside).await.unwrap(), (false, None, Vec::new()));
    }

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
}
