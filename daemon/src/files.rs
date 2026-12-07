//! Reading a few lines of a file for a client: the answer to whether a file path in a chat reply
//! names a file on the daemon's machine. Every client reads the same answer here.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use notify::{RecursiveMode, Watcher};
use tokio::sync::mpsc;
use wheel_proto::ServerMsg;

use crate::dirs::expand_home;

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

/// The largest image file sent whole.
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

/// An image file read for a client: its MIME type and bytes, or why there are none.
#[derive(Debug, PartialEq)]
pub(crate) struct Image {
    pub path: String,
    pub found: bool,
    pub mime: Option<&'static str>,
    pub bytes: Vec<u8>,
    pub error: Option<String>,
    /// The file's size and modification time, when found.
    pub version: Option<String>,
    /// The file is still at the version the client holds, so `bytes` is empty.
    pub unchanged: bool,
}

/// The MIME type of an image file by its extension, for the five types a reply may show.
fn image_mime(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

/// The bytes of the image at `path`, unless it is still at version `unless`. A relative path is
/// read against `cwd`.
pub(crate) fn image(path: &str, cwd: Option<&str>, unless: Option<&str>) -> Image {
    let expanded = expand_home(path.trim());
    let missing = |path: String, error: Option<String>| Image {
        path,
        found: false,
        mime: None,
        bytes: Vec::new(),
        error,
        version: None,
        unchanged: false,
    };
    let joined = if Path::new(&expanded).is_absolute() {
        expanded.clone()
    } else if let Some(cwd) = cwd.filter(|c| Path::new(&expand_home(c)).is_absolute()) {
        format!("{}/{expanded}", expand_home(cwd).trim_end_matches('/'))
    } else {
        return missing(expanded, None);
    };
    let Ok(real) = std::fs::canonicalize(&joined) else {
        return missing(expanded, None);
    };
    let real_str = real.to_string_lossy().into_owned();
    let Ok(meta) = std::fs::metadata(&real) else {
        return missing(real_str, None);
    };
    if !meta.is_file() {
        return missing(real_str, None);
    }
    let Some(mime) = image_mime(&real) else {
        return missing(real_str, Some("not an image file".into()));
    };
    if meta.len() > MAX_IMAGE_BYTES {
        return missing(
            real_str,
            Some(format!("image over {} MB", MAX_IMAGE_BYTES >> 20)),
        );
    }
    let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let version = format!("{}-{modified}", meta.len());
    if unless == Some(version.as_str()) {
        return Image { path: real_str, found: true, mime: Some(mime), bytes: Vec::new(), error: None, version: Some(version), unchanged: true };
    }
    match std::fs::read(&real) {
        Ok(bytes) => Image {
            path: real_str,
            found: true,
            mime: Some(mime),
            bytes,
            error: None,
            version: Some(version),
            unchanged: false,
        },
        Err(e) => missing(real_str, Some(format!("cannot read: {e}"))),
    }
}

/// Answer `file_image` and log what was asked and how many bytes went back.
pub(crate) fn file_image(req: u64, path: &str, cwd: Option<&str>, unless: Option<&str>) -> ServerMsg {
    use base64::Engine;
    let img = image(path, cwd, unless);
    tracing::info!(
        path, ?cwd, resolved = %img.path, found = img.found, mime = ?img.mime,
        bytes = img.bytes.len(), unchanged = img.unchanged, error = ?img.error, "file_image"
    );
    ServerMsg::FileImage {
        req,
        path: img.path,
        found: img.found,
        mime: img.mime.map(str::to_string),
        data: (img.found && !img.unchanged)
            .then(|| base64::engine::general_purpose::STANDARD.encode(&img.bytes)),
        error: img.error,
        version: img.version,
        unchanged: img.unchanged,
    }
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
        let wait = std::time::Duration::from_secs(10);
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
        let wait = std::time::Duration::from_secs(10);
        std::fs::rename(root.join("a"), root.join("x")).unwrap();
        let gone = tokio::time::timeout(wait, rx.recv()).await.unwrap().unwrap();
        assert!(matches!(gone, wheel_proto::ServerMsg::FileChanged { ref path, found: false, .. } if path == "a/b/f.rs"), "{gone:?}");
        std::fs::rename(root.join("x"), root.join("a")).unwrap();
        let back = tokio::time::timeout(wait, rx.recv()).await.unwrap().unwrap();
        assert!(matches!(back, wheel_proto::ServerMsg::FileChanged { found: true, .. }), "{back:?}");
    }
    use super::*;

    #[test]
    fn an_image_file_comes_back_whole_and_other_files_do_not() {
        let dir = crate::test_support::scratch();
        let png = [0x89u8, b'P', b'N', b'G', 1, 2, 3];
        std::fs::write(dir.join("a.PNG"), png).unwrap();
        std::fs::write(dir.join("notes.txt"), "hi").unwrap();
        let cwd = dir.to_string_lossy().into_owned();
        let img = image("a.PNG", Some(&cwd), None);
        assert!(img.found, "{img:?}");
        assert_eq!(
            (img.mime, img.bytes.as_slice()),
            (Some("image/png"), png.as_slice())
        );
        let again = image("a.PNG", Some(&cwd), img.version.as_deref());
        assert!(again.found && again.unchanged && again.bytes.is_empty(), "{again:?}");
        std::fs::write(dir.join("a.PNG"), [0x89u8, b'P', b'N', b'G', 9]).unwrap();
        let rewritten = image("a.PNG", Some(&cwd), img.version.as_deref());
        assert!(!rewritten.unchanged && rewritten.bytes.len() == 5, "{rewritten:?}");
        std::fs::write(dir.join("d.svg"), "<svg/>").unwrap();
        assert_eq!(image("d.svg", Some(&cwd), None).mime, Some("image/svg+xml"));
        let text = image("notes.txt", Some(&cwd), None);
        assert!(
            !text.found && text.error.as_deref() == Some("not an image file"),
            "{text:?}"
        );
        let none = image("none.png", Some(&cwd), None);
        assert!(!none.found && none.error.is_none());
        assert!(
            !image("a.PNG", None, None).found,
            "a relative path with no cwd is not found"
        );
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
