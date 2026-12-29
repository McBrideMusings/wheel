//! The files of the daemon's machine a client reads: a few lines of one, to say whether a file path
//! in a chat reply names a file, and a picture's or video's bytes over HTTP (`GET /file`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use notify::{RecursiveMode, Watcher};
use tokio::sync::mpsc;
use wheel_proto::hosts::{query_value, FILE_PATH_HEADER};
use wheel_proto::ServerMsg;

use crate::dirs::expand_home;
use crate::server::{AppState, Caller, Listener};

/// How many bytes of a file are looked at, so a log of gigabytes costs the same as a note.
const MAX_BYTES: u64 = 2 * 1024 * 1024;
/// Context lines each side of the wanted line when the request names none.
const DEFAULT_CONTEXT: u32 = 5;
/// The most context lines a request may ask for.
const MAX_CONTEXT: u32 = 200;

/// What `peek` found.
#[derive(Debug, PartialEq)]
pub(crate) struct Peek {
    pub path: String,
    pub found: bool,
    pub start: u32,
    pub lines: Vec<String>,
    pub error: Option<String>,
}

/// The lines of `path` around `line`, or the first ones with no `line`. A relative path is read
/// against `cwd`.
pub(crate) fn peek(path: &str, cwd: Option<&str>, line: Option<u32>, context: Option<u32>) -> Peek {
    let expanded = expand_home(path.trim());
    let missing = |error: Option<String>| Peek {
        path: expanded.clone(),
        found: false,
        start: 1,
        lines: Vec::new(),
        error,
    };
    let joined = if Path::new(&expanded).is_absolute() {
        expanded.clone()
    } else if let Some(cwd) = cwd.filter(|c| Path::new(&expand_home(c)).is_absolute()) {
        format!("{}/{expanded}", expand_home(cwd).trim_end_matches('/'))
    } else {
        return missing(None);
    };
    let Ok(real) = std::fs::canonicalize(&joined) else {
        return missing(None);
    };
    if !std::fs::metadata(&real).is_ok_and(|m| m.is_file()) {
        return missing(None);
    }
    let real_str = real.to_string_lossy().into_owned();
    // A context of 0 with no line asks only whether the file is there: nothing is read.
    if line.is_none() && context == Some(0) {
        return Peek {
            path: real_str,
            found: true,
            start: 1,
            lines: Vec::new(),
            error: None,
        };
    }
    let found = |start: u32, lines: Vec<String>, error: Option<String>| Peek {
        path: real_str.clone(),
        found: true,
        start,
        lines,
        error,
    };
    let mut bytes = Vec::new();
    let read = std::fs::File::open(&real).and_then(|f| f.take(MAX_BYTES).read_to_end(&mut bytes));
    if let Err(e) = read {
        let why = match e.kind() {
            std::io::ErrorKind::PermissionDenied => "permission denied".to_string(),
            _ => format!("cannot read: {e}"),
        };
        return found(1, Vec::new(), Some(why));
    }
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return found(1, Vec::new(), Some("binary file".into()));
    }
    let truncated = bytes.len() as u64 == MAX_BYTES;
    let text = String::from_utf8_lossy(&bytes);
    let context = context.unwrap_or(DEFAULT_CONTEXT).min(MAX_CONTEXT) as usize;
    let all: Vec<&str> = text.lines().collect();
    let (first, last) = match line {
        Some(line) => {
            let line = (line.max(1) as usize).min(all.len().max(1));
            (line.saturating_sub(context).max(1), line + context)
        }
        None => (1, context * 2 + 1),
    };
    if truncated && line.is_some_and(|l| l as usize > all.len()) {
        return found(
            1,
            Vec::new(),
            Some("that line is past the first 2 MB of the file".into()),
        );
    }
    let lines: Vec<String> = all
        .iter()
        .skip(first - 1)
        .take(last + 1 - first)
        .map(|l| l.to_string())
        .collect();
    found(first as u32, lines, None)
}

/// Answer `file_peek` and log what was asked and what came back.
pub(crate) fn file_peek(
    req: u64,
    path: &str,
    cwd: Option<&str>,
    line: Option<u32>,
    context: Option<u32>,
) -> ServerMsg {
    let p = peek(path, cwd, line, context);
    tracing::debug!(
        path, ?cwd, ?line, resolved = %p.path, found = p.found, start = p.start,
        count = p.lines.len(), error = ?p.error, "file_peek"
    );
    ServerMsg::FilePeek {
        req,
        path: p.path,
        found: p.found,
        start: p.start,
        lines: p.lines,
        error: p.error,
        watched: false,
    }
}

/// A save is often a remove and a create: events are read once they pause this long.
const WATCH_QUIET: Duration = Duration::from_millis(300);
/// The longest a folder that never pauses (a build) holds a change back.
const WATCH_MOST: Duration = Duration::from_secs(2);

/// One watched request, and what it was last told.
struct Asked {
    path: String,
    cwd: Option<String>,
    resolved: String,
    found: bool,
}

/// Requests by the real path they found. Ordered, so a folder's files follow it.
type Watched = Arc<Mutex<BTreeMap<PathBuf, Vec<Asked>>>>;

/// The files one connection asked wheeld to watch (`file_watch`). A file is covered by flat watches
/// of its own folder and, under its request's `cwd`, of each folder above it up to `cwd`, so a
/// folder on the way renamed is seen; a recursive watch of `cwd` (a home folder) can need more
/// inotify watches than the machine allows.
#[derive(Default)]
pub(crate) struct FileWatches {
    files: Watched,
    watcher: Option<crate::fswatch::Handle>,
    folders: HashSet<PathBuf>,
}

impl FileWatches {
    /// Answer `file_watch` as a `file_peek` of context 0, and watch the file when it is there.
    pub(crate) fn watch(
        &mut self,
        req: u64,
        path: String,
        cwd: Option<String>,
        out: &mpsc::Sender<ServerMsg>,
    ) -> ServerMsg {
        let mut p = peek(&path, cwd.as_deref(), None, Some(0));
        let mut watched = false;
        if p.found {
            let real = PathBuf::from(&p.path);
            let top = cwd
                .as_deref()
                .and_then(|c| std::fs::canonicalize(expand_home(c)).ok())
                .filter(|c| real.starts_with(c));
            let folders: Vec<PathBuf> = match (&top, real.parent()) {
                (Some(top), Some(folder)) => folder
                    .ancestors()
                    .take_while(|d| d.starts_with(top))
                    .map(Path::to_path_buf)
                    .collect(),
                (None, Some(folder)) => vec![folder.to_path_buf()],
                (_, None) => Vec::new(),
            };
            if !folders.is_empty() && folders.iter().all(|folder| self.cover(folder, out)) {
                watched = true;
                // Looked at again once watched, so a change in between is in this answer.
                p = peek(&path, cwd.as_deref(), None, Some(0));
                let mut files = self.files.lock().unwrap();
                let asked = files.entry(real).or_default();
                asked.retain(|a| a.path != path || a.cwd != cwd);
                asked.push(Asked {
                    path: path.clone(),
                    cwd: cwd.clone(),
                    resolved: p.path.clone(),
                    found: p.found,
                });
            }
        }
        tracing::debug!(%path, ?cwd, resolved = %p.path, found = p.found, watched, "file_watch");
        ServerMsg::FilePeek {
            req,
            path: p.path,
            found: p.found,
            start: p.start,
            lines: p.lines,
            error: p.error,
            watched,
        }
    }

    /// Watch `folder` unless it already is. False when it cannot be watched.
    fn cover(&mut self, folder: &Path, out: &mpsc::Sender<ServerMsg>) -> bool {
        if self.folders.contains(folder) {
            return true;
        }
        if self.watcher.is_none() {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();
            let files = self.files.clone();
            let made = crate::fswatch::watcher(move |event: notify::Result<notify::Event>| {
                let Ok(event) = event else { return };
                let files = files.lock().unwrap();
                for path in event.paths {
                    // Most events under a project folder (a build's) touch no watched file.
                    if under(&files, &path).next().is_some() {
                        let _ = tx.send(path);
                    }
                }
            });
            match made {
                Ok(watcher) => {
                    self.watcher = Some(watcher);
                    tokio::spawn(report(rx, self.files.clone(), out.clone()));
                }
                Err(e) => {
                    tracing::warn!(error = %e, "cannot make a file watcher");
                    return false;
                }
            }
        }
        let Some(watcher) = self.watcher.as_mut() else { return false };
        match watcher.watch(folder, RecursiveMode::NonRecursive) {
            Ok(()) => {
                self.folders.insert(folder.to_path_buf());
                true
            }
            Err(e) => {
                tracing::warn!(dir = %folder.display(), error = %e, "cannot watch a file's folder");
                false
            }
        }
    }
}

/// The watched files at `path` or below it.
fn under<'a>(files: &'a BTreeMap<PathBuf, Vec<Asked>>, path: &'a Path) -> impl Iterator<Item = (&'a PathBuf, &'a Vec<Asked>)> {
    files.range(path.to_path_buf()..).take_while(move |(real, _)| real.starts_with(path))
}

/// Send `file_changed` for each watched request whose answer moved, until the watcher is dropped
/// with its connection.
async fn report(mut rx: tokio::sync::mpsc::UnboundedReceiver<PathBuf>, files: Watched, out: mpsc::Sender<ServerMsg>) {
    while let Some(first) = rx.recv().await {
        let mut paths: HashSet<PathBuf> = crate::fswatch::settle(&mut rx, WATCH_QUIET, WATCH_MOST).await.into_iter().collect();
        paths.insert(first);
        for msg in changes(&files, &paths) {
            if out.send(msg).await.is_err() {
                return;
            }
        }
    }
}

/// Look again at every watched request at or below `paths`, and say which answers moved.
fn changes(files: &Watched, paths: &HashSet<PathBuf>) -> Vec<ServerMsg> {
    let mut files = files.lock().unwrap();
    let touched: HashSet<PathBuf> = paths
        .iter()
        .flat_map(|path| under(&files, path).map(|(real, _)| real.clone()))
        .collect();
    let mut out = Vec::new();
    for real in touched {
        for asked in files.get_mut(&real).into_iter().flatten() {
            let p = peek(&asked.path, asked.cwd.as_deref(), None, Some(0));
            if p.found == asked.found && p.path == asked.resolved {
                continue;
            }
            (asked.found, asked.resolved) = (p.found, p.path.clone());
            tracing::info!(path = %asked.path, cwd = ?asked.cwd, resolved = %p.path, found = p.found, "file_changed");
            out.push(ServerMsg::FileChanged {
                path: asked.path.clone(),
                cwd: asked.cwd.clone(),
                resolved: p.path,
                found: p.found,
            });
        }
    }
    out
}

/// The extensions `GET /file` serves: the pictures a client draws and the videos and sounds its `Video` plays.
const MEDIA: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "svg", "mp4", "m4v", "mov", "m4a", "mp3", "aac", "wav"];

/// `path` as a file on this machine, a relative one read against `cwd`: the file with its
/// symlinks followed, or why it is not served.
pub(crate) fn any_file(path: &str, cwd: Option<&str>) -> Result<PathBuf, (StatusCode, String)> {
    let expanded = expand_home(path.trim());
    let missing = || (StatusCode::NOT_FOUND, format!("no file at {expanded}"));
    let joined = if Path::new(&expanded).is_absolute() {
        expanded.clone()
    } else {
        let cwd = cwd.map(expand_home).filter(|c| Path::new(c).is_absolute()).ok_or_else(missing)?;
        format!("{}/{expanded}", cwd.trim_end_matches('/'))
    };
    let real = std::fs::canonicalize(joined).map_err(|_| missing())?;
    if !real.is_file() {
        return Err(missing());
    }
    Ok(real)
}

/// `path` as a media file on this machine, as [`any_file`] finds it.
pub(crate) fn media(path: &str, cwd: Option<&str>) -> Result<PathBuf, (StatusCode, String)> {
    let real = any_file(path, cwd)?;
    let extension = real.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    if !extension.is_some_and(|e| MEDIA.contains(&e.as_str())) {
        return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, "not an image, video or sound file".into()));
    }
    Ok(real)
}

/// The file a `GET`, `PUT` or `POST /file/link` query names: a Files pane's (`pane=`), any file
/// (`any=1`, which a client opens in another app), else a picture, video or sound (`path=`, `cwd=`).
fn named(state: &AppState, query: &HashMap<String, String>, must_exist: bool) -> Result<PathBuf, (StatusCode, String)> {
    if query.contains_key("pane") {
        return crate::fs_pane::asked(state, query, must_exist).map_err(|r| (r.0, r.1));
    }
    let asked = query.get("path").map(String::as_str).unwrap_or_default();
    let cwd = query.get("cwd").map(String::as_str);
    if query.get("any").is_some_and(|a| a == "1") {
        any_file(asked, cwd)
    } else {
        media(asked, cwd)
    }
}

/// How long a signed link lasts after its last request: a player asks for ranges all through
/// playback, so each one keeps the link alive, and one left alone stops working soon.
const LINK_IDLE: Duration = Duration::from_secs(10 * 60);

/// The longest a signed link lasts, however often it is asked for: longer than any one video.
const LINK_MAX: Duration = Duration::from_secs(12 * 60 * 60);

/// What a signed link serves, and to whom.
struct Link {
    file: PathBuf,
    /// The listener that signed it; the link works on that kind only.
    listener: Listener,
    /// The paired device that asked for it, whose revoking ends it.
    device: Option<String>,
    made: Instant,
    asked: Instant,
}

impl Link {
    fn over(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.asked) >= LINK_IDLE || now.saturating_duration_since(self.made) >= LINK_MAX
    }
}

/// The signed links, by link id.
static LINKS: Mutex<BTreeMap<String, Link>> = Mutex::new(BTreeMap::new());

/// A new link id for `file`, asked for on `listener` by `caller`, dropping every link that is over.
fn sign(file: PathBuf, listener: Listener, caller: &Caller, now: Instant) -> String {
    let mut raw = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut raw))
        .expect("the system's random source is readable");
    let id: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let mut links = LINKS.lock().unwrap();
    links.retain(|_, link| !link.over(now));
    let device = match caller {
        Caller::Device(id) => Some(id.clone()),
        Caller::Local | Caller::Child(_) => None,
    };
    links.insert(id.clone(), Link { file, listener, device, made: now, asked: now });
    id
}

/// The file link `id` serves on `listener`: none when it is over, was signed on another kind of
/// listener, or its device is no longer `paired`. Asking keeps it from going idle.
fn signed(id: &str, listener: Listener, now: Instant, paired: impl Fn(&str) -> bool) -> Option<PathBuf> {
    let mut links = LINKS.lock().unwrap();
    let link = links.get_mut(id)?;
    if link.over(now) || link.device.as_deref().is_some_and(|device| !paired(device)) {
        links.remove(id);
        return None;
    }
    // A tailnet connection's number differs on every request; its kind is what counts.
    if std::mem::discriminant(&link.listener) != std::mem::discriminant(&listener) {
        return None;
    }
    link.asked = now;
    Some(link.file.clone())
}

/// The largest file `PUT /file` takes: an editor saves text of at most 10 MB (ADR-0068), and a
/// file opened in another app from a copy is saved back whole, whatever its kind.
const PUT_MOST: usize = 64 * 1024 * 1024;

/// `GET /file?pane=…&path=…`: any file under a Files pane's folder; `PUT` the same writes one
/// (`crate::fs_pane`). `GET /file?path=…&cwd=…`: an image, video or sound file's bytes, with the token of
/// the socket as a bearer token; with `any=1`, any file, and `PUT /file?path=…` writes one back
/// (a copy opened in another app, ADR-0068). Ranges and `If-None-Match` work as for any file.
/// `POST /file/link?…` signs a link to the file the same query names, `/file/link/<id>/<name>`,
/// which serves it with no token, on the same kind of listener only, until it goes unasked for
/// [`LINK_IDLE`], reaches [`LINK_MAX`] or its device is revoked: a player streams from it.
pub(crate) fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(
            "/file",
            get(get_file).put(crate::fs_pane::put_file).layer(axum::extract::DefaultBodyLimit::max(PUT_MOST)),
        )
        .route("/file/link", axum::routing::post(post_link))
        .route("/file/link/{id}/{name}", get(get_link))
        .with_state(state)
}

async fn get_file(
    State(state): State<Arc<AppState>>,
    axum::Extension(listener): axum::Extension<Listener>,
    Query(query): Query<HashMap<String, String>>,
    req: axum::extract::Request,
) -> Response {
    let headers = req.headers().clone();
    if let Err(status) = state.admit("file", &headers, crate::uploads::bearer(&headers), listener) {
        return status.into_response();
    }
    let file = match named(&state, &query, true) {
        Ok(file) => file,
        Err((status, why)) => {
            tracing::info!(query = ?query, status = status.as_u16(), %why, "file refused");
            return (status, why).into_response();
        }
    };
    tracing::info!(query = ?query, resolved = %file.display(), "file asked");
    let mut response = crate::web::serve_file("file", &file, &headers, req).await;
    if let Ok(path) = HeaderValue::from_str(&query_value(&file.to_string_lossy())) {
        response.headers_mut().insert(FILE_PATH_HEADER, path);
    }
    response
}

async fn post_link(
    State(state): State<Arc<AppState>>,
    axum::Extension(listener): axum::Extension<Listener>,
    Query(query): Query<HashMap<String, String>>,
    headers: axum::http::HeaderMap,
) -> Response {
    let caller = match state.admit("file link", &headers, crate::uploads::bearer(&headers), listener) {
        Ok(caller) => caller,
        Err(status) => return status.into_response(),
    };
    match named(&state, &query, true) {
        Ok(file) => {
            let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let id = sign(file.clone(), listener, &caller, Instant::now());
            tracing::info!(file = %file.display(), "file link signed");
            format!("/file/link/{id}/{}", query_value(&name)).into_response()
        }
        Err((status, why)) => {
            tracing::info!(query = ?query, status = status.as_u16(), %why, "file link refused");
            (status, why).into_response()
        }
    }
}

async fn get_link(
    State(state): State<Arc<AppState>>,
    axum::Extension(listener): axum::Extension<Listener>,
    axum::extract::Path((id, _name)): axum::extract::Path<(String, String)>,
    req: axum::extract::Request,
) -> Response {
    let paired = |device: &str| {
        // Watched before the check, so a revoke between the two still cuts this connection.
        state.links.watch(listener, device);
        let paired = state.devices.name(device).is_some();
        if paired {
            state.links.bind(listener, device);
        }
        paired
    };
    let Some(file) = signed(&id, listener, Instant::now(), paired) else {
        return (StatusCode::NOT_FOUND, "no such link, or it is over").into_response();
    };
    let headers = req.headers().clone();
    crate::web::serve_file("file link", &file, &headers, req).await
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn a_watched_file_is_reported_when_it_goes_and_comes_back_and_not_when_saved_over() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap().display().to_string();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/a.rs"), "a").unwrap();
        let (out, mut rx) = tokio::sync::mpsc::channel(8);
        let mut watches = super::FileWatches::default();
        let first = watches.watch(1, "sub/a.rs".into(), Some(cwd.clone()), &out);
        assert!(matches!(first, wheel_proto::ServerMsg::FilePeek { found: true, watched: true, .. }));
        let wait = crate::test_support::HANG;
        // Replaced whole, as an editor saves: still there, so nothing is said.
        std::fs::write(dir.path().join("sub/tmp"), "b").unwrap();
        std::fs::rename(dir.path().join("sub/tmp"), dir.path().join("sub/a.rs")).unwrap();
        assert!(tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv()).await.is_err());
        // Its folder renamed: the event names the folder, not the file.
        std::fs::rename(dir.path().join("sub"), dir.path().join("moved")).unwrap();
        let gone = tokio::time::timeout(wait, rx.recv()).await.unwrap().unwrap();
        assert!(matches!(gone, wheel_proto::ServerMsg::FileChanged { ref path, found: false, .. } if path == "sub/a.rs"), "{gone:?}");
        std::fs::rename(dir.path().join("moved"), dir.path().join("sub")).unwrap();
        let back = tokio::time::timeout(wait, rx.recv()).await.unwrap().unwrap();
        assert!(matches!(back, wheel_proto::ServerMsg::FileChanged { found: true, .. }), "{back:?}");
    }

    #[tokio::test]
    async fn a_file_under_the_cwd_watches_its_folders_up_to_the_cwd_and_no_other() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for sub in ["a/b", "other/deep", "more"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        std::fs::write(root.join("a/b/f.rs"), "f").unwrap();
        let (out, _rx) = tokio::sync::mpsc::channel(8);
        let mut watches = super::FileWatches::default();
        let reply = watches.watch(1, "a/b/f.rs".into(), Some(root.display().to_string()), &out);
        assert!(matches!(reply, wheel_proto::ServerMsg::FilePeek { found: true, watched: true, .. }), "{reply:?}");
        assert_eq!(
            watches.folders,
            std::collections::HashSet::from([root.join("a/b"), root.join("a"), root.clone()])
        );
    }

    #[tokio::test]
    async fn a_watched_file_is_reported_when_a_folder_above_it_is_renamed_away_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/b/f.rs"), "f").unwrap();
        let (out, mut rx) = tokio::sync::mpsc::channel(8);
        let mut watches = super::FileWatches::default();
        watches.watch(1, "a/b/f.rs".into(), Some(root.display().to_string()), &out);
        let wait = crate::test_support::HANG;
        std::fs::rename(root.join("a"), root.join("x")).unwrap();
        let gone = tokio::time::timeout(wait, rx.recv()).await.unwrap().unwrap();
        assert!(matches!(gone, wheel_proto::ServerMsg::FileChanged { ref path, found: false, .. } if path == "a/b/f.rs"), "{gone:?}");
        std::fs::rename(root.join("x"), root.join("a")).unwrap();
        let back = tokio::time::timeout(wait, rx.recv()).await.unwrap().unwrap();
        assert!(matches!(back, wheel_proto::ServerMsg::FileChanged { found: true, .. }), "{back:?}");
    }
    use super::*;

    #[test]
    fn a_signed_link_serves_its_file_and_an_idle_one_is_dropped() {
        let (start, file) = (Instant::now(), PathBuf::from("/tmp/a.mp4"));
        let id = sign(file.clone(), Listener::Local, &Caller::Local, start);
        let ask = |id: &str, at| signed(id, Listener::Local, at, |_| true);
        assert_eq!(ask(&id, start), Some(file));
        assert_eq!(ask("nope", start), None);
        assert_eq!(ask(&id, start + LINK_IDLE), None);
        assert!(!LINKS.lock().unwrap().contains_key(&id), "an idle link is dropped when asked");
    }

    #[test]
    fn a_link_asked_for_all_along_still_ends_at_its_longest_life() {
        let start = Instant::now();
        let id = sign(PathBuf::from("/tmp/a.mp4"), Listener::Local, &Caller::Local, start);
        let ask = |at| signed(&id, Listener::Local, at, |_| true);
        let step = LINK_IDLE - Duration::from_secs(1);
        let mut at = start;
        while at + step < start + LINK_MAX {
            at += step;
            assert!(ask(at).is_some(), "{:?} in", at - start);
        }
        assert_eq!(ask(start + LINK_MAX), None);
    }

    #[test]
    fn a_link_works_on_its_kind_of_listener_only_and_ends_with_its_device() {
        let start = Instant::now();
        let device = Caller::Device("d7".into());
        let id = sign(PathBuf::from("/tmp/a.mp4"), Listener::Tailnet(1), &device, start);
        for other in [Listener::Local, Listener::Remote(0)] {
            assert_eq!(signed(&id, other, start, |_| true), None);
        }
        assert!(signed(&id, Listener::Tailnet(2), start, |d| d == "d7").is_some(), "another connection of the kind");
        assert_eq!(signed(&id, Listener::Tailnet(1), start, |_| false), None);
    }

    #[test]
    fn any_file_serves_a_file_of_any_kind_and_no_folder() {
        let dir = crate::test_support::scratch();
        std::fs::write(dir.join("notes.txt"), "hi").unwrap();
        let cwd = dir.to_string_lossy().into_owned();
        assert!(any_file("notes.txt", Some(&cwd)).is_ok_and(|p| p.ends_with("notes.txt")));
        assert_eq!(any_file(&cwd, None).unwrap_err().0, StatusCode::NOT_FOUND, "a folder");
    }

    #[test]
    fn media_names_pictures_videos_and_sounds_and_nothing_else() {
        let dir = crate::test_support::scratch();
        std::fs::write(dir.join("a.PNG"), "x").unwrap();
        std::fs::write(dir.join("b.mp4"), "x").unwrap();
        std::fs::write(dir.join("c.m4a"), "x").unwrap();
        std::fs::write(dir.join("notes.txt"), "hi").unwrap();
        let cwd = dir.to_string_lossy().into_owned();
        assert!(media("a.PNG", Some(&cwd)).is_ok_and(|p| p.ends_with("a.PNG")));
        assert!(media("b.mp4", Some(&cwd)).is_ok());
        assert!(media("c.m4a", Some(&cwd)).is_ok(), "a sound a Video plays");
        let status = |path: &str, cwd: Option<&str>| media(path, cwd).unwrap_err().0;
        assert_eq!(status("notes.txt", Some(&cwd)), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(status("none.png", Some(&cwd)), StatusCode::NOT_FOUND);
        assert_eq!(status("a.PNG", None), StatusCode::NOT_FOUND, "a relative path with no cwd");
    }

    #[test]
    fn lines_around_the_wanted_one_and_the_first_lines_without_one() {
        let dir = crate::test_support::scratch();
        let body: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        std::fs::write(dir.join("a.txt"), body).unwrap();
        let cwd = dir.to_string_lossy().into_owned();
        let p = peek("a.txt", Some(&cwd), Some(10), Some(2));
        assert_eq!((p.found, p.start), (true, 8));
        assert_eq!(
            p.lines,
            ["line 8", "line 9", "line 10", "line 11", "line 12"]
        );
        let p = peek("a.txt", Some(&cwd), Some(1), Some(2));
        assert_eq!((p.start, p.lines.len()), (1, 3));
        let p = peek("a.txt", Some(&cwd), Some(30), Some(2));
        assert_eq!(
            (p.start, p.lines.last().map(String::as_str)),
            (28, Some("line 30"))
        );
        let p = peek("a.txt", Some(&cwd), None, None);
        assert_eq!((p.start, p.lines.len()), (1, 11));
    }

    #[test]
    fn a_path_that_is_not_a_file_is_not_found() {
        let dir = crate::test_support::scratch();
        let cwd = dir.to_string_lossy().into_owned();
        assert!(!peek("nope.txt", Some(&cwd), None, None).found);
        assert!(
            !peek(&cwd, None, None, None).found,
            "a folder is not a file"
        );
        assert!(!peek("relative.txt", None, None, None).found);
    }

    #[test]
    fn a_context_of_zero_with_no_line_only_says_the_file_is_there() {
        let dir = crate::test_support::scratch();
        std::fs::write(dir.join("big.bin"), [0u8; 16]).unwrap();
        let p = peek(&dir.join("big.bin").to_string_lossy(), None, None, Some(0));
        assert_eq!((p.found, p.lines.len(), p.error), (true, 0, None));
    }

    #[test]
    fn a_binary_file_exists_but_gives_no_lines() {
        let dir = crate::test_support::scratch();
        std::fs::write(dir.join("b.bin"), [1u8, 0, 2, 3]).unwrap();
        let p = peek(&dir.join("b.bin").to_string_lossy(), None, None, None);
        assert_eq!(
            (p.found, p.lines.len(), p.error.as_deref()),
            (true, 0, Some("binary file"))
        );
    }
}
