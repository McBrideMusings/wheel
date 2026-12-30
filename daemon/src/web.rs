//! Web panes: each shows an artifact, a page of HTML named by a scope and a name rather than by a
//! path. wheeld looks the name up in that scope's `wheel.toml` (`artifacts.rs`), serves the folder
//! the page really sits in at `/artifacts/<pane>/` behind the daemon token, and watches it: a
//! change to any file in it sends every client `pane_reload`.
//!
//! A pane also gets a data directory of its own, under the daemon's instance directory and keyed by
//! the pane, served under the reserved `data/` prefix of the pane's URL. So the artifact's own files
//! stay read-only static content, and one machine artifact open in two projects reads and writes two
//! separate directories. The pane watches both, and both send the same `pane_reload`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post, put};
use axum::Extension;
use axum::Router;
use tower_http::services::ServeFile;
use notify::{EventKind, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use wheel_proto::{plain_name, ArtifactRef, Node, PaneKind, WatchInfo, WatchRole};

use crate::server::{AppState, Listener};

/// Changes this close together send one `pane_reload`: an editor's save is often several writes.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(200);

/// The longest a burst of changes that never goes quiet holds its reader back: a folder being
/// filled reloads its page at most this often.
pub(crate) const SETTLE_MOST: Duration = Duration::from_secs(2);

/// The cookie a page's own requests (its stylesheets, scripts, images) carry the token in, since
/// only the URL a client opens has `?token=`.
const COOKIE: &str = "wheel_token";

/// The one URL prefix a web pane serves from its own data directory instead of from the artifact's
/// folder. Reserved both ways: [`crate::artifacts`] reports an artifact folder holding a directory
/// of this name as a problem, because no request could ever reach it.
pub(crate) const DATA: &str = "data";

/// What a document wheeld serves may run, unless its page opts out (ADR-0084): script files of its
/// own address, so no script from another site and none written into the page.
pub(crate) const CONTENT_POLICY: &str = "script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; object-src 'none'; base-uri 'self'";

/// The document types that run script, which the policy goes on.
const DOCUMENTS: [&str; 5] = ["text/html", "application/xhtml+xml", "image/svg+xml", "text/xml", "application/xml"];

/// How far into a page's file its opt-out is looked for.
const HEAD_BYTES: u64 = 64 * 1024;

/// Put [`CONTENT_POLICY`] on a document that names no policy of its own.
pub(crate) fn add_content_policy(response: &mut Response) {
    let headers = response.headers_mut();
    let document = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| DOCUMENTS.contains(&v.split(';').next().unwrap_or_default().trim()));
    if document {
        headers.entry(header::CONTENT_SECURITY_POLICY).or_insert(HeaderValue::from_static(CONTENT_POLICY));
    }
}

/// The content of `<meta name="<name>" content="…">` in `html`.
pub(crate) fn meta_content<'a>(html: &'a str, name: &str) -> Option<&'a str> {
    let at = html.find(&format!("name=\"{name}\""))?;
    let tag_start = html[..at].rfind('<')?;
    let tag = &html[tag_start..at + html[at..].find('>')?];
    if !tag.starts_with("<meta") {
        return None;
    }
    let rest = &tag[tag.find("content=\"")? + "content=\"".len()..];
    Some(&rest[..rest.find('"')?])
}

/// Take the policy off the answer for a page's `file` that opts out, with
/// `<meta name="wheel-scripts" content="any">`: a page file says it, never what the page loads.
pub(crate) fn honour_opt_out(response: &mut Response, file: &Path) {
    use std::io::Read as _;
    if !response.headers().contains_key(header::CONTENT_SECURITY_POLICY) {
        return;
    }
    let mut head = Vec::new();
    let read = std::fs::File::open(file).and_then(|f| f.take(HEAD_BYTES).read_to_end(&mut head));
    if read.is_ok() && meta_content(&String::from_utf8_lossy(&head), "wheel-scripts") == Some("any") {
        response.headers_mut().remove(header::CONTENT_SECURITY_POLICY);
    }
}

/// One of a web pane's two directory watches. Dropping it stops the watch.
pub(crate) struct Watch {
    artifact: ArtifactRef,
    role: WatchRole,
    /// The folder the watch is for; an artifact's moves when its entry is repointed.
    dir: Arc<Mutex<String>>,
    /// Where the watch is now; the task moves it as the folder comes and goes. None while it
    /// could not be set, until a retry sets it.
    at: Arc<Mutex<Option<Target>>>,
    task: JoinHandle<()>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        // The task owns the watcher, so ending it stops the watch.
        self.task.abort();
    }
}

/// The path a watch is on.
#[derive(Debug, Clone, PartialEq)]
struct Target {
    /// The real path (`/private/tmp`, not `/tmp`): events name real paths.
    path: PathBuf,
    /// `path` is the nearest existing folder above a missing one, watched for it to appear.
    waiting: bool,
    /// The folder's device and inode, so one removed and made again is another target.
    id: Option<(u64, u64)>,
}

impl Target {
    /// Where a watch of `dir` belongs: on `dir` when it exists, else on the nearest folder above
    /// it that does. None when no folder above it exists.
    fn of(dir: &Path) -> Option<Target> {
        let (path, waiting) = if dir.is_dir() {
            (dir, false)
        } else {
            (dir.ancestors().skip(1).find(|a| a.is_dir())?, true)
        };
        use std::os::unix::fs::MetadataExt;
        Some(Target {
            path: path.canonicalize().unwrap_or_else(|_| path.to_path_buf()),
            waiting,
            id: std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino())),
        })
    }

    /// Whether a change at `path` is one a page in the folder could show.
    fn shows(&self, role: WatchRole, path: &Path) -> bool {
        !self.waiting && path.starts_with(&self.path) && !unshown(&self.path, role, path)
    }
}

/// Whether `path`, below a watched folder `root`, is left out of what decides a reload: a hidden
/// file, never served; a temporary file a write is renamed from; an artifact's own `data/`, which
/// the pane's data directory answers for; the logs of the pane's own page runs, which are wheeld's
/// bookkeeping and would rerun a page that runs a command as it loads.
fn unshown(root: &Path, role: WatchRole, path: &Path) -> bool {
    let temporary = path.strip_prefix(root).is_ok_and(|below| {
        below.components().any(|c| {
            let name = c.as_os_str().to_string_lossy();
            name.ends_with('~') || name.ends_with(".tmp") || name.ends_with(".swp")
        })
    });
    let elsewhere = match role {
        WatchRole::Artifact => DATA,
        WatchRole::Data => crate::page_run::RUNS,
    };
    temporary || hidden(root, path) || path.starts_with(root.join(elsewhere))
}

/// What each file under a watched folder held when last weighed, so a change that leaves every
/// file as it was reloads nothing.
#[derive(Default)]
struct Seen {
    /// None for a file whose bytes are not known, which counts as changed when next weighed.
    files: BTreeMap<PathBuf, Option<[u8; 32]>>,
    /// Some file under the folder is not in `files`, so one gone unrecorded may have been shown.
    partial: bool,
    /// The folder, for [`Seen::digest`] to walk when not every file is in `files`.
    folder: Option<(Target, WatchRole)>,
}

impl Seen {
    /// The most files kept, and the most one walk reads.
    const MOST: usize = 4096;
    /// A file larger than this is taken as changed unread: hashing it would cost more than the
    /// reload saves.
    const LARGEST: u64 = 256 << 20;
    /// How far a file's change time may trail the clock.
    const CLOCK_SLACK: Duration = Duration::from_millis(20);

    /// What the folder of `target` holds now. A file changed at or after `shown` is not known: the
    /// page may have loaded what it held before. None for a page about to be told to reload.
    fn of(target: &Target, role: WatchRole, shown: Option<SystemTime>) -> Seen {
        let mut seen = Seen { folder: Some((target.clone(), role)), ..Seen::default() };
        if !target.waiting {
            seen.weigh(target, role, &target.path, shown.map(|at| at - Self::CLOCK_SLACK));
        }
        seen
    }

    /// Record what each of `paths` (files or folders, there or gone) holds now; true when any file
    /// appeared, went or differs from what was recorded.
    fn changed(&mut self, target: &Target, role: WatchRole, paths: &[PathBuf]) -> bool {
        let mut changed = false;
        for path in paths {
            changed |= self.weigh(target, role, path, None);
        }
        changed
    }

    /// One digest of every file's path and what it holds, the same for the same folder in a later
    /// wheeld. A file whose bytes are not known is read now, one too large by its length and change
    /// time, as is every file of a folder with more than are kept.
    fn digest(&self) -> String {
        use sha2::Digest;
        use std::os::unix::fs::MetadataExt;
        let mut all = sha2::Sha256::new();
        if self.partial {
            match &self.folder {
                Some((target, role)) => stamp(target, *role, &target.path, &mut all),
                // Never the same twice.
                None => all.update(format!("{:?}", SystemTime::now())),
            }
            return hex(&all.finalize());
        }
        for (path, held) in &self.files {
            all.update(path.as_os_str().as_encoded_bytes());
            all.update([0]);
            let held = held.or_else(|| match std::fs::metadata(path) {
                Ok(m) if m.len() > Self::LARGEST => {
                    Some(sha2::Sha256::digest(format!("{} {} {}", m.len(), m.ctime(), m.ctime_nsec())).into())
                }
                _ => digest(path),
            });
            all.update(held.unwrap_or_default());
        }
        hex(&all.finalize())
    }

    fn weigh(&mut self, target: &Target, role: WatchRole, path: &Path, since: Option<SystemTime>) -> bool {
        let under: Vec<PathBuf> = self
            .files
            .range(path.to_path_buf()..)
            .map(|(p, _)| p)
            .take_while(|p| p.starts_with(path))
            .cloned()
            .collect();
        let mut before: BTreeMap<PathBuf, Option<[u8; 32]>> =
            under.into_iter().filter_map(|p| self.files.remove_entry(&p)).collect();
        let mut now = Vec::new();
        let whole = walk(target, role, path, since, &mut now);
        let gone_unrecorded = before.is_empty() && self.partial && std::fs::symlink_metadata(path).is_err();
        let mut changed = !whole || gone_unrecorded;
        self.partial |= !whole;
        for (file, held) in now {
            changed |= held.is_none() || before.remove(&file) != Some(held);
            if self.files.len() < Self::MOST {
                self.files.insert(file, held);
            } else {
                self.partial = true;
            }
        }
        changed || !before.is_empty()
    }
}

/// Add the path, length and change time of each file at or under `path` to `all`.
fn stamp(target: &Target, role: WatchRole, path: &Path, all: &mut sha2::Sha256) {
    use sha2::Digest;
    use std::os::unix::fs::MetadataExt;
    let Ok(own) = std::fs::symlink_metadata(path) else { return };
    if own.is_dir() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| e.path()).collect();
        entries.sort_unstable();
        for entry in entries.iter().filter(|p| target.shows(role, p)) {
            stamp(target, role, entry, all);
        }
        return;
    }
    // What a link to a file names; the link itself when it names a folder or nothing.
    let m = std::fs::metadata(path).ok().filter(|m| m.is_file()).unwrap_or(own);
    all.update(path.as_os_str().as_encoded_bytes());
    all.update(format!("\0{} {} {}\0", m.len(), m.ctime(), m.ctime_nsec()));
}

/// Add each file at or under `path` to `found` with its digest, None where the bytes are not known.
/// False when there are more than [`Seen::MOST`], and the rest were left.
fn walk(
    target: &Target,
    role: WatchRole,
    path: &Path,
    since: Option<SystemTime>,
    found: &mut Vec<(PathBuf, Option<[u8; 32]>)>,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => {
            found.push((path.to_path_buf(), None));
            return true;
        }
    };
    if meta.is_dir() {
        let Ok(entries) = std::fs::read_dir(path) else {
            found.push((path.to_path_buf(), None));
            return true;
        };
        let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        entries.sort_unstable();
        return entries
            .iter()
            .filter(|p| target.shows(role, p))
            .all(|p| walk(target, role, p, since, found));
    }
    if found.len() >= Seen::MOST {
        return false;
    }
    let held = match std::fs::metadata(path) {
        Ok(m) if m.is_file() => {
            let changed_at = SystemTime::UNIX_EPOCH
                + Duration::new(m.ctime().try_into().unwrap_or_default(), m.ctime_nsec() as u32);
            let unread = m.len() > Seen::LARGEST || since.is_some_and(|since| changed_at >= since);
            (!unread).then(|| digest(path)).flatten()
        }
        // A link to a folder, or to nothing: what it names is what it holds.
        _ => std::fs::read_link(path).ok().map(|to| {
            use sha2::Digest;
            sha2::Sha256::digest(to.as_os_str().as_encoded_bytes()).into()
        }),
    };
    found.push((path.to_path_buf(), held));
    true
}

/// [`Seen::of`] off the runtime's threads.
async fn baseline(target: Option<Target>, role: WatchRole, shown: Option<SystemTime>) -> Seen {
    let Some(target) = target else { return Seen::default() };
    tokio::task::spawn_blocking(move || Seen::of(&target, role, shown))
        .await
        .unwrap_or_else(|_| Seen { partial: true, ..Seen::default() })
}

/// What `page_reloads.rs` calls the folder a web pane watches as `role`.
fn part(role: WatchRole) -> &'static str {
    match role {
        WatchRole::Artifact => "artifact",
        WatchRole::Data => "data",
    }
}

/// `seen` and a digest of all of it.
async fn weighed(seen: Seen) -> (Seen, String) {
    let weighed = tokio::task::spawn_blocking(move || {
        let digest = seen.digest();
        (seen, digest)
    });
    // Counts as changed when compared with anything.
    weighed.await.unwrap_or_else(|_| (Seen { partial: true, ..Seen::default() }, "unknown".into()))
}

/// `bytes` in hexadecimal.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The SHA-256 of the file at `path`, read in pieces.
pub(crate) fn digest(path: &Path) -> Option<[u8; 32]> {
    use sha2::Digest;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hash = sha2::Sha256::new();
    std::io::copy(&mut file, &mut hash).ok()?;
    Some(hash.finalize().into())
}

/// Move `watcher` off `from` and onto where a watch of `dir` belongs now.
fn arm<W: Watcher>(
    watcher: &mut W,
    from: Option<&Target>,
    pane: &str,
    role: WatchRole,
    dir: &str,
) -> Result<Target, String> {
    if let Some(from) = from {
        // A removed folder may have taken its watch with it already.
        let _ = watcher.unwatch(&from.path);
    }
    // The folder can appear or go between choosing the path and watching it, and the event that
    // says so lands before the watch does: keep a watch only once its path still belongs.
    for _ in 0..8 {
        let to = Target::of(Path::new(dir)).ok_or("no folder above it exists")?;
        // Above a missing folder only its own entries matter, never the whole tree below.
        let mode = if to.waiting {
            RecursiveMode::NonRecursive
        } else {
            RecursiveMode::Recursive
        };
        watcher
            .watch(&to.path, mode)
            .map_err(|e| format!("{}: {e}", to.path.display()))?;
        if Target::of(Path::new(dir)).as_ref() == Some(&to) {
            tracing::info!(%pane, ?role, %dir, watching = %to.path.display(), waiting = to.waiting, "watching web pane");
            return Ok(to);
        }
        let _ = watcher.unwatch(&to.path);
    }
    Err("the folder kept appearing and going".into())
}

/// How long a watch that could not be set waits before trying again.
const RETRY: Duration = Duration::from_secs(1);

/// How an artifact's watch learns its entry was repointed: it watches the `wheel.toml` files the
/// entry depends on, and reads the entry again only when one of them changes.
struct Follow {
    /// The `wheel.toml` files the entry depends on.
    files: Vec<PathBuf>,
    /// Reads the folder the watch belongs on now, from the entry afresh. None when the entry names
    /// no folder at the moment, which keeps the watch where it is.
    read: Arc<dyn Fn() -> Option<String> + Send + Sync>,
}

/// Where a post's renderer watch waits while no renderer can be found: a hidden name beside the
/// `wheel.toml` that does not exist, so the watch sits on the folder above and reloads nothing
/// until the entry is read again and names a renderer.
fn no_renderer_dir(registry: &Path) -> PathBuf {
    registry.with_file_name(".wheel-no-renderer")
}

/// A watch on the folders holding `files`, sending on the returned channel whenever one of the
/// files itself is touched. The folders are watched rather than the files because editors replace
/// a file by renaming a new one onto it, which ends a watch on the old file. Dropping the watchers
/// stops them.
pub(crate) fn watch_files(
    files: &[PathBuf],
) -> Result<(Vec<crate::fswatch::Handle>, mpsc::UnboundedReceiver<()>), String> {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut watchers = Vec::new();
    for file in files {
        let parent = file.parent().ok_or("it has no folder")?;
        let parent = parent
            .canonicalize()
            .map_err(|e| format!("{}: {e}", parent.display()))?;
        let real = parent.join(file.file_name().ok_or("it names no file")?);
        let folder = parent.clone();
        let tx = tx.clone();
        let mut watcher =
            crate::fswatch::watcher(move |event: notify::Result<notify::Event>| {
                if let Ok(event) = event {
                    // A rescan of the folder may hide a change to the file.
                    let rescan = event.need_rescan() && event.paths.iter().any(|p| p == &folder);
                    if !matches!(event.kind, EventKind::Access(_)) && (event.paths.contains(&real) || rescan) {
                        let _ = tx.send(());
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        watcher
            .watch(&parent, RecursiveMode::NonRecursive)
            .map_err(|e| format!("{}: {e}", parent.display()))?;
        watchers.push(watcher);
    }
    Ok((watchers, rx))
}

/// The folder a watch starts on, and how it learns the folder moved (None: it never does).
struct Folder {
    dir: String,
    follow: Option<Follow>,
}

impl AppState {
    /// Where every web pane's own data directory sits: under the instance directory, beside the
    /// token and the saved layout. Never inside an artifact's folder and never in a project's
    /// working tree, so nothing a pane is given dirties a repo or is shared between panes.
    fn panes_root(&self) -> PathBuf {
        self.instance_dir.join("panes")
    }

    /// Web pane `pane`'s own data directory, `panes/<pane>/` under the instance directory. Keyed by
    /// the pane and never by the artifact, so one machine artifact open in two projects gets two
    /// directories. Refused unless the pane's id is one plain name — the rule an artifact's name
    /// goes through too — because a saved layout a person can edit names the pane, and this
    /// directory is made and removed as the pane comes and goes.
    pub(crate) fn pane_data_dir(&self, pane: &str) -> Result<PathBuf, String> {
        plain_name("a pane id", pane)?;
        Ok(self.panes_root().join(pane))
    }

    /// How a watch of `artifact`'s own folder follows its entry: every file its scope reads, and
    /// the folder the entry resolved through them names now.
    fn entry_follow(&self, artifact: &ArtifactRef, cwd: &str) -> Follow {
        let (scope, space, name, machine_file) = (
            artifact.scope(),
            cwd.to_string(),
            artifact.name().to_string(),
            self.machine_file.clone(),
        );
        Follow {
            files: self.artifact_registries(scope, cwd),
            read: Arc::new(move || {
                let entry = crate::artifacts::find(scope, &space, &machine_file, &name).ok()??;
                Some(entry.watch_dir()?.display().to_string())
            }),
        }
    }

    /// Show artifact `artifact` in web pane `pane`, whose space's directory is `cwd`: make the
    /// pane's data directory, watch both of the pane's roots from now on, replacing any earlier
    /// watch of that pane, and start refreshing if the artifact's entry declares a command. A
    /// change under either directory sends `pane_reload`. While a directory is missing its watch
    /// waits on the folder above it, and moves back onto it once it appears, which also reloads; a
    /// watch that cannot be set is retried every second. The artifact's watch re-reads its entry
    /// when its `wheel.toml` changes (for a post, either scope's, since its renderer is looked up in
    /// both) and moves onto the folder the entry names now, which also reloads. Call
    /// from inside the tokio runtime. The pane serves whatever is there throughout.
    pub(crate) fn show_artifact(&self, pane: &str, artifact: &ArtifactRef, cwd: &str) {
        let mut watches: Vec<Watch> = Vec::new();
        // A post is drawn by its renderer's page from its own folder, so those are the two
        // folders to watch; the pane's data directory is then only where a refresh would write.
        let mut post_dir: Option<PathBuf> = None;
        let entry = self.artifact_entry(artifact, cwd);
        if let Ok(Some(post)) = &entry {
            if let Some(renderer) = &post.renderer {
                post_dir = post.watch_dir();
                let scope = artifact.scope();
                let (machine_file, space, name) = (
                    self.machine_file.clone(),
                    cwd.to_string(),
                    artifact.name().to_string(),
                );
                let none = no_renderer_dir(&self.artifact_registry(scope, cwd));
                let dir = match self.renderer_located(renderer, cwd) {
                    Ok(located) => located.root,
                    Err(why) => {
                        tracing::warn!(%pane, %renderer, %why, "the post's renderer is not usable; watching for it to appear");
                        none.clone()
                    }
                };
                // The renderer is looked up in both scopes, so every file of both is watched.
                let files = wheel_proto::SCOPE_ORDER
                    .into_iter()
                    .flat_map(|scope| self.artifact_registries(scope, cwd))
                    .collect();
                let follow = Follow {
                    files,
                    read: Arc::new(move || {
                        let renderer =
                            crate::artifacts::find(scope, &space, &machine_file, &name).ok()??.renderer?;
                        // A file caught mid-save does not parse; keep the watch where it is
                        // rather than moving it to the waiting folder and back.
                        if wheel_proto::SCOPE_ORDER.into_iter().any(|scope| {
                            crate::artifacts::find(scope, &space, &machine_file, &renderer).is_err()
                        }) {
                            return None;
                        }
                        Some(
                            crate::artifacts::renderer_located_in(&machine_file, &renderer, &space)
                                .map_or(none.clone(), |l| l.root)
                                .display()
                                .to_string(),
                        )
                    }),
                };
                watches.extend(self.spawn_watch(
                    pane,
                    artifact,
                    WatchRole::Artifact,
                    &dir,
                    Some(follow),
                ));
            }
        }
        match entry.map(|e| e.filter(|e| e.renderer.is_none())) {
            Ok(Some(entry)) => match entry.watch_dir() {
                Some(dir) => {
                    let follow = self.entry_follow(artifact, cwd);
                    watches.extend(self.spawn_watch(
                        pane,
                        artifact,
                        WatchRole::Artifact,
                        &dir,
                        Some(follow),
                    ))
                }
                None => {
                    tracing::warn!(%pane, entry = %entry.file.display(), "the artifact's entry names no page; nothing to watch until the pane shows it again")
                }
            },
            Ok(None) if post_dir.is_some() => {}
            Ok(None) => {
                tracing::warn!(%pane, scope = artifact.scope().name(), name = artifact.name(), "no entry for the artifact; nothing to watch until the pane shows it again")
            }
            Err(e) => {
                tracing::warn!(%pane, error = %e, "the artifact's wheel.toml cannot be read; nothing to watch until the pane shows it again")
            }
        }
        match self.pane_data_dir(pane) {
            Ok(dir) => {
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    tracing::warn!(%pane, dir = %dir.display(), error = %e, "could not make the pane's data directory; it serves nothing under data/");
                }
                let (watched, follow) = match post_dir.as_deref() {
                    Some(post) => {
                        (post, Some(self.entry_follow(artifact, cwd)))
                    }
                    None => (dir.as_path(), None),
                };
                watches.extend(self.spawn_watch(pane, artifact, WatchRole::Data, watched, follow));
                // A refresh writes there and nowhere else, so a pane with no data directory to
                // name gets no runner either rather than a command with nowhere to put its work.
                if post_dir.is_none() {
                    self.start_refresh(pane, artifact, cwd, dir);
                } else {
                    self.stop_refresh(pane);
                }
            }
            Err(e) => {
                tracing::warn!(%pane, error = %e, "no data directory for this pane; it serves nothing under data/ and nothing refreshes it");
                self.stop_refresh(pane);
            }
        }
        self.watchers
            .lock()
            .unwrap()
            .insert(pane.to_string(), watches);
        self.start_builtin_feed(pane, artifact, cwd);
    }

    /// One watch of `dir` for pane `pane`, running until the [`Watch`] is dropped. None when the
    /// platform would not give the daemon a watcher at all, which no retry would change: the pane
    /// serves that directory's files throughout, it just will not reload on its own.
    fn spawn_watch(
        &self,
        pane: &str,
        artifact: &ArtifactRef,
        role: WatchRole,
        dir: &Path,
        follow: Option<Follow>,
    ) -> Option<Watch> {
        let dir = dir.display().to_string();
        let dir = dir.as_str();
        let (tx, rx) = mpsc::unbounded_channel::<notify::Event>();
        let watching = pane.to_string();
        let watcher =
            crate::fswatch::watcher(move |event: notify::Result<notify::Event>| match event {
                Ok(event) if !matches!(event.kind, EventKind::Access(_)) => {
                    let _ = tx.send(event);
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(pane = %watching, error = %e, "web pane watch error"),
            });
        match watcher {
            Ok(w) => Some(self.run_watch(
                w,
                rx,
                pane,
                artifact,
                role,
                Folder {
                    dir: dir.to_string(),
                    follow,
                },
            )),
            Err(e) => {
                tracing::warn!(%pane, ?role, %dir, error = %e, "could not watch the web pane's folder; it will not reload");
                None
            }
        }
    }

    /// Set `watcher` on `dir` and keep it there, sending `pane_reload` for what `rx` receives
    /// from it. Generic over the watcher so a test can hand it one that refuses.
    fn run_watch<W: Watcher + Send + 'static>(
        &self,
        mut watcher: W,
        mut rx: mpsc::UnboundedReceiver<notify::Event>,
        pane: &str,
        artifact: &ArtifactRef,
        role: WatchRole,
        folder: Folder,
    ) -> Watch {
        let Folder { dir, follow } = folder;
        let dir = dir.as_str();
        // The page loads from now on, so a file changed later than this may not be what it got.
        let asked = SystemTime::now();
        let first = arm(&mut watcher, None, pane, role, dir)
            .inspect_err(|e| tracing::warn!(%pane, ?role, %dir, error = %e, "could not watch the web pane's folder; retrying every second"))
            .ok();
        // Armed before the first read of the entry, so a change between the two is not lost.
        let mut registry = follow.as_ref().and_then(|f| {
            watch_files(&f.files)
                .inspect_err(|e| tracing::warn!(%pane, ?role, files = ?f.files, error = %e, "could not watch the artifact's wheel.toml; a repoint will not be noticed"))
                .ok()
        });
        let at = Arc::new(Mutex::new(first));
        let state = self.me.clone();
        let shown = Arc::new(Mutex::new(dir.to_string()));
        let (id, mut folder, now, shown_dir) =
            (pane.to_string(), dir.to_string(), at.clone(), shown.clone());
        let task = tokio::spawn(async move {
            // The entry is read once to start with, then whenever its file changes.
            let mut check = follow.is_some();
            let first = now.lock().unwrap().clone();
            let armed = first.is_some();
            let (mut seen, held) = weighed(baseline(first, role, Some(asked)).await).await;
            // One not armed yet reloads once it is.
            if armed {
                let Some(state) = state.upgrade() else { return };
                state.page_shows(&id, part(role), held);
            }
            loop {
                // The entry was repointed: leave the old folder, watch the new one, and reload,
                // since the page is a different one now.
                let named = match follow.as_ref().filter(|_| check) {
                    // The entry is a file read, off the runtime's threads.
                    Some(f) => {
                        check = false;
                        let read = f.read.clone();
                        tokio::task::spawn_blocking(move || read())
                            .await
                            .ok()
                            .flatten()
                    }
                    None => None,
                };
                if let Some(next) = named.filter(|d| *d != folder) {
                    let was = now.lock().unwrap().clone();
                    tracing::info!(pane = %id, ?role, from = %folder, to = %next, "artifact repointed; moving the watch");
                    folder = next;
                    *shown_dir.lock().unwrap() = folder.clone();
                    let armed = arm(&mut watcher, was.as_ref(), &id, role, &folder)
                        .inspect_err(|e| tracing::warn!(pane = %id, ?role, dir = %folder, error = %e, "could not watch the web pane's folder; retrying every second"))
                        .ok();
                    while rx.try_recv().is_ok() {}
                    let (back, held) = weighed(baseline(armed.clone(), role, None).await).await;
                    seen = back;
                    *now.lock().unwrap() = armed;
                    tracing::info!(pane = %id, ?role, path = %folder, changes = 0, appeared = false, "pane reload");
                    let Some(state) = state.upgrade() else { return };
                    state.page_changed(&id, part(role), held);
                    continue;
                }
                let Some(was) = now.lock().unwrap().clone() else {
                    tokio::time::sleep(RETRY).await;
                    let Ok(next) = arm(&mut watcher, None, &id, role, &folder) else {
                        continue;
                    };
                    while rx.try_recv().is_ok() {}
                    let (back, held) = weighed(baseline(Some(next.clone()), role, None).await).await;
                    seen = back;
                    // Whatever changed while nothing watched is unknown, so the page reloads.
                    if !next.waiting {
                        tracing::info!(pane = %id, ?role, path = %folder, changes = 0, appeared = true, "pane reload");
                        let Some(state) = state.upgrade() else { return };
                        state.page_changed(&id, part(role), held);
                    }
                    *now.lock().unwrap() = Some(next);
                    continue;
                };
                let event = tokio::select! {
                    event = rx.recv() => match event {
                        Some(event) => event,
                        None => return,
                    },
                    // The entry's file could not be watched: try again, and read the entry once
                    // set, since whatever changed meanwhile is unknown.
                    () = tokio::time::sleep(RETRY), if follow.is_some() && registry.is_none() => {
                        if let Some(f) = &follow {
                            registry = watch_files(&f.files).ok();
                            check = registry.is_some();
                        }
                        continue;
                    }
                    // The entry's file changed: look again at where the entry points.
                    Some(()) = async {
                        match registry.as_mut() {
                            Some((_, rx)) => rx.recv().await,
                            None => std::future::pending().await,
                        }
                    } => {
                        // A save is often several writes; one read covers them.
                        if let Some((_, rx)) = registry.as_mut() {
                            crate::fswatch::settle(rx, DEBOUNCE, SETTLE_MOST).await;
                        }
                        check = true;
                        continue;
                    }
                };
                // Reload once the folder has been quiet for DEBOUNCE: a script filling it writes
                // file after file, and each would reload the page.
                let mut events = vec![event];
                events.extend(crate::fswatch::settle(&mut rx, DEBOUNCE, SETTLE_MOST).await);
                // What no page shows (`.git` churn, a temporary file) is left out; the rename onto
                // the real name is not.
                let mut touched: Vec<PathBuf> = events
                    .iter()
                    .flat_map(|e| e.paths.iter())
                    .filter(|p| was.shows(role, p))
                    .cloned()
                    .collect();
                touched.sort_unstable();
                touched.dedup();
                let shown = touched.first().cloned();
                // A folder removed and made again within one debounce still exists, but a watch
                // on it may have died with the old one, so any event on the folder itself re-arms.
                let root_touched =
                    !was.waiting && events.iter().any(|e| e.paths.contains(&was.path));
                let moved = Target::of(Path::new(&folder)).as_ref() != Some(&was);
                if root_touched || moved {
                    let next = arm(&mut watcher, Some(&was), &id, role, &folder)
                        .inspect_err(|e| tracing::warn!(pane = %id, ?role, dir = %folder, error = %e, "could not watch the web pane's folder; retrying every second"))
                        .ok();
                    *now.lock().unwrap() = next;
                }
                let next = now.lock().unwrap().clone();
                let appeared = was.waiting && next.as_ref().is_some_and(|t| !t.waiting);
                if was.waiting && !appeared {
                    continue;
                }
                // A folder that appeared, went or was replaced is another page. In the same one,
                // only a file that differs from what was last seen is: a rescan or an event on the
                // folder itself compares all of it.
                if appeared || next.as_ref() != Some(&was) {
                    seen = baseline(next, role, None).await;
                } else {
                    if touched.is_empty() {
                        continue;
                    }
                    let (back, changed) = tokio::task::spawn_blocking(move || {
                        let changed = seen.changed(&was, role, &touched);
                        (seen, changed)
                    })
                    .await
                    .unwrap_or_else(|_| (Seen { partial: true, ..Seen::default() }, true));
                    seen = back;
                    if !changed {
                        tracing::debug!(pane = %id, ?role, changes = events.len(), "files left as they were; no reload");
                        continue;
                    }
                }
                let path = shown.unwrap_or_else(|| PathBuf::from(&folder));
                tracing::info!(pane = %id, ?role, path = %path.display(), changes = events.len(), appeared, "pane reload");
                let (back, held) = weighed(seen).await;
                seen = back;
                let Some(state) = state.upgrade() else { return };
                state.page_changed(&id, part(role), held);
            }
        });
        Watch {
            artifact: artifact.clone(),
            role,
            dir: shown,
            at,
            task,
        }
    }

    /// Stop showing web pane `pane`'s artifact: stop refreshing it, stop both its watches and
    /// remove its data directory. The directory belongs to the pane, so whatever a refresh left in
    /// it goes with the pane rather than being inherited by whatever the pane shows next.
    pub(crate) fn drop_artifact(&self, pane: &str) {
        // Before the directory goes: dropping the runner cancels every run of this pane in flight,
        // which kills its command, so nothing is still writing what is about to be removed.
        self.stop_refresh(pane);
        self.stop_builtin_feed(pane);
        self.drop_page(pane);
        if self.watchers.lock().unwrap().remove(pane).is_some() {
            tracing::info!(%pane, "stopped watching web pane");
        }
        let Ok(dir) = self.pane_data_dir(pane) else {
            return;
        };
        // The caller holds the spaces lock, and a refresh may have filled the directory with a large
        // tree. Renaming is one step on the same filesystem, so the pane's directory is gone (and a
        // pane shown again makes a fresh one) before this returns; deleting the renamed tree
        // happens on its own thread, off the lock.
        static GONE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = GONE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let gone = self.panes_root().join(format!(".gone-{nanos}-{n}"));
        match std::fs::rename(&dir, &gone) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                tracing::warn!(%pane, dir = %dir.display(), error = %e, "could not remove the pane's data directory");
                return;
            }
        }
        let pane = pane.to_string();
        std::thread::spawn(move || match std::fs::remove_dir_all(&gone) {
            Ok(()) => {
                tracing::info!(%pane, dir = %gone.display(), "removed the pane's data directory")
            }
            Err(e) => {
                tracing::warn!(%pane, dir = %gone.display(), error = %e, "could not remove the pane's data directory")
            }
        });
    }

    /// Finish removals a stop interrupted: `drop_artifact` renames a pane's data directory to
    /// `.gone-*` and deletes it on a thread, which dies with the daemon. A pane id never starts
    /// with a dot, so nothing else lives under these names.
    pub(crate) fn sweep_removed_pane_dirs(&self) {
        let Ok(entries) = std::fs::read_dir(self.panes_root()) else {
            return;
        };
        let left: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".gone-"))
            .map(|e| e.path())
            .collect();
        if left.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            for dir in left {
                match std::fs::remove_dir_all(&dir) {
                    Ok(()) => {
                        tracing::info!(dir = %dir.display(), "removed a pane data directory left from the last run")
                    }
                    Err(e) => {
                        tracing::warn!(dir = %dir.display(), error = %e, "could not remove a pane data directory left from the last run")
                    }
                }
            }
        });
    }

    /// Remove every directory under `panes/` that no pane in `named` owns. A pane's directory goes
    /// when the pane does, but a crash between the two, or a deleted layout whose pane ids start
    /// again at p1, leaves one behind for the next pane with that id to inherit. Called once, on
    /// restore, with the web panes the loaded layout names.
    pub(crate) fn sweep_pane_data(&self, named: &std::collections::HashSet<&str>) {
        let root = self.panes_root();
        let entries = match std::fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                tracing::warn!(dir = %root.display(), error = %e, "could not list the pane data directories to sweep");
                return;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry
                .file_name()
                .to_str()
                .is_some_and(|n| named.contains(n))
            {
                continue;
            }
            let removed = match entry.file_type() {
                Ok(t) if t.is_dir() => std::fs::remove_dir_all(&path),
                _ => std::fs::remove_file(&path),
            };
            match removed {
                Ok(()) => {
                    tracing::info!(dir = %path.display(), "swept a pane data directory no layout names")
                }
                Err(e) => {
                    tracing::warn!(dir = %path.display(), error = %e, "could not sweep a pane data directory no layout names")
                }
            }
        }
    }

    /// Every directory every web pane watches, sorted by pane and then by role, so a pane's
    /// artifact row comes before its data row.
    pub(crate) fn watches(&self) -> Vec<WatchInfo> {
        let mut all: Vec<_> = self
            .watchers
            .lock()
            .unwrap()
            .iter()
            .flat_map(|(pane, watches)| {
                watches.iter().map(|w| {
                    let at = w.at.lock().unwrap();
                    WatchInfo {
                        pane: pane.clone(),
                        role: w.role,
                        scope: w.artifact.scope(),
                        name: w.artifact.name().to_string(),
                        dir: w.dir.lock().unwrap().clone(),
                        watching: at.as_ref().map(|t| t.path.to_string_lossy().into_owned()),
                        waiting: at.as_ref().is_some_and(|t| t.waiting),
                    }
                })
            })
            .collect();
        all.sort_by(|a, b| (&a.pane, a.role).cmp(&(&b.pane, b.role)));
        all
    }

    /// Where web pane or artifact card `pane` looks for the file at `path`: None when there is no
    /// such page, an error when its artifact's page is not anywhere. A path under the reserved `data/` prefix
    /// comes from the pane's own data directory, every other path from the folder the artifact's
    /// page really sits in, and the empty path is that page; the artifact's own `data/`, which the
    /// entry reader reports as a problem, is therefore unreachable. [`resolve`] confines both the
    /// same: nothing a request names may leave its root.
    fn serve(&self, pane: &str, path: &str) -> Option<Result<Serve, String>> {
        let (artifact, cwd) = self.page_artifact(pane)?;
        if let Some(path) = under_data(path) {
            // A post's `data/` is the post's own folder; any other pane's is its data directory.
            if let Ok(crate::artifacts::Located {
                data: Some(post), ..
            }) = self.artifact_located(&artifact, &cwd)
            {
                return Some(Ok(Serve {
                    base: post.clone(),
                    root: post,
                    name: String::new(),
                    path: path.to_string(),
                    post: true,
                }));
            }
            return Some(Ok(Serve {
                base: self.instance_dir.clone(),
                root: self.panes_root(),
                name: pane.to_string(),
                path: path.to_string(),
                post: false,
            }));
        }
        Some(self.artifact_located(&artifact, &cwd).map(|located| {
            let path = if path.is_empty() {
                located.page
            } else {
                path.to_string()
            };
            // The root is the folder itself, so there is no name under it and nothing for it to
            // stay inside but itself.
            Serve {
                base: located.root.clone(),
                root: located.root,
                name: String::new(),
                path,
                post: false,
            }
        }))
    }

    /// The file on disk that page `pane` serves at `path`, confined exactly as a request for it
    /// is: an error when the page serves no such file.
    pub(crate) fn page_file(&self, pane: &str, path: &str) -> Result<PathBuf, String> {
        if let Some(page) = self.plugin_page(pane) {
            let page = page?;
            let folder = page.folder().ok_or_else(|| format!("the backend of plugin {} serves this page, so {path:?} names no file", page.host.plugin))?;
            return resolve(folder, "", path).ok_or_else(|| format!("{path:?} is no file in the page's folder"));
        }
        let serve = self.serve(pane, path).ok_or_else(|| format!("no web pane {pane}"))??;
        if !inside(&serve.root, &serve.base) {
            return Err("the page's folder leads out of its directory".into());
        }
        resolve(&serve.root, &serve.name, &serve.path)
            .ok_or_else(|| format!("{path:?} is no file in the page's folder"))
    }
}

/// Where one request's file is looked for.
struct Serve {
    /// The directory the root has to stay inside: the instance's, for a pane's data directory.
    base: PathBuf,
    /// The root the name resolves under.
    root: PathBuf,
    /// The one name under the root: the pane's own directory, or nothing for an artifact's folder.
    name: String,
    /// The path under that name.
    path: String,
    /// Whether the root is a post's own folder, which answers a request for the folder itself with
    /// the list of its files.
    post: bool,
}

/// The path under the reserved `data/` prefix, or None when `path` is not under it: `database` is
/// not `data`, and `data` alone is the directory itself.
fn under_data(path: &str) -> Option<&str> {
    let rest = path.strip_prefix(DATA)?;
    match rest.strip_prefix('/') {
        Some(rest) => Some(rest),
        None => rest.is_empty().then_some(rest),
    }
}

/// Whether `path` really sits inside `within`, following every symlink in both: a new artifact's
/// default root inside the directory it belongs to (the space's, or the instance's), or the panes'
/// root inside the instance directory. A cloned repo can ship `.wheel` as a symlink, and `resolve`
/// confines the files it serves to its root the same way.
pub(crate) fn inside(path: &Path, within: &Path) -> bool {
    match (path.canonicalize(), within.canonicalize()) {
        (Ok(path), Ok(within)) => path.starts_with(within),
        _ => false,
    }
}

/// Whether `path` under `root` has a component starting with `.`.
fn hidden(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root)
        .map(|rel| {
            rel.components()
                .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
        })
        .unwrap_or(false)
}

/// Each web pane in the tree, with the artifact it shows.
pub(crate) fn web_panes(space: &wheel_proto::SpaceInfo) -> Vec<(&str, &ArtifactRef)> {
    space.trees().flat_map(web_panes_in).collect()
}

fn web_panes_in(node: &Node) -> Vec<(&str, &ArtifactRef)> {
    match node {
        Node::Pane {
            id,
            kind: PaneKind::Web { artifact, .. },
            ..
        } => vec![(id, artifact)],
        Node::Pane { .. } => vec![],
        Node::Split { a, b, .. } => {
            let mut all = web_panes_in(a);
            all.extend(web_panes_in(b));
            all
        }
    }
}

/// The page-facing endpoints answer for a pane that is a web pane and a caller holding the token;
/// the status and message to refuse with otherwise.
fn page_for(
    state: &AppState,
    listener: Listener,
    pane: &str,
    via: &str,
    headers: &HeaderMap,
) -> Result<Arc<crate::page::Page>, (StatusCode, String)> {
    authorize(state, listener, via, Some(pane), headers, None).map_err(|status| (status, String::new()))?;
    state.page(pane).map_err(|why| {
        tracing::warn!(via, %why, "page request refused");
        (StatusCode::NOT_FOUND, why)
    })
}

/// A page-facing request let in from its head alone: the pane, the name its handler logs under and
/// the pane's page. An extractor ahead of the body's runs first, so a refused request's body is
/// never read.
struct PageCall {
    pane: String,
    via: String,
    page: Arc<crate::page::Page>,
}

impl axum::extract::FromRequestParts<Arc<AppState>> for PageCall {
    type Rejection = (StatusCode, String);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let listener = crate::server::listener_of(parts).map_err(|status| (status, String::new()))?;
        let path = parts.uri.path().strip_prefix("/artifacts/").unwrap_or_default();
        let pane = path.split('/').next().unwrap_or_default().to_string();
        let via = format!("artifacts {path}");
        let page = page_for(state, listener, &pane, &via, &parts.headers)?;
        Ok(Self { pane, via, page })
    }
}

/// `GET /artifacts/<pane>/.wheel/agents`: the agents whose program is found on this machine.
async fn page_agents(
    State(state): State<Arc<AppState>>,
    Extension(listener): Extension<Listener>,
    UrlPath(pane): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let via = format!("artifacts {pane}/.wheel/agents");
    if let Err(r) = page_for(&state, listener, &pane, &via, &headers) {
        return r.into_response();
    }
    axum::Json(state.page_agents()).into_response()
}

/// `POST /artifacts/<pane>/.wheel/agent`: a page asks for `{agent, prompt}` to open as a chat pane
/// right of its own (`page_agent.rs`). The reply names the pane.
async fn page_agent(
    State(state): State<Arc<AppState>>,
    PageCall { pane, via, .. }: PageCall,
    body: axum::body::Bytes,
) -> Response {
    if body.len() > crate::page::MAX_VALUE {
        return (StatusCode::PAYLOAD_TOO_LARGE, "the request is over 1 MiB").into_response();
    }
    let req: crate::page_agent::PageAgent = match serde_json::from_slice(&body) {
        Ok(req) => req,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, format!("the body is not {{agent, prompt}}: {e}"))
                .into_response()
        }
    };
    let agent = req.agent.clone();
    match state.page_agent(&pane, req).await {
        Ok(opened) => {
            tracing::info!(via, %agent, pane = %opened, "agent chat opened for a page");
            axum::Json(serde_json::json!({ "pane": opened })).into_response()
        }
        Err(why) => {
            tracing::warn!(via, %agent, %why, "agent chat refused");
            (StatusCode::BAD_REQUEST, why).into_response()
        }
    }
}

/// `GET /artifacts/<pane>/.wheel/<name>`: a file every page may link (`page_files.rs`).
async fn page_file(
    State(state): State<Arc<AppState>>,
    Extension(listener): Extension<Listener>,
    UrlPath((pane, name)): UrlPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let via = format!("artifacts {pane}/.wheel/{name}");
    if let Err(r) = page_for(&state, listener, &pane, &via, &headers) {
        return r.into_response();
    }
    state.page_file_response(&pane, &name)
}

/// `PUT /artifacts/<pane>/.wheel/state/<key>`: store the request body, which must be JSON, as the
/// page's value for `key`.
async fn page_state(
    PageCall { via, page, .. }: PageCall,
    UrlPath(params): UrlPath<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let key = params.get("key").map(String::as_str).unwrap_or_default();
    if let Err(why) = plain_name("a state key", key) {
        tracing::warn!(via, %why, "page state refused");
        return (StatusCode::BAD_REQUEST, why).into_response();
    }
    if body.len() > crate::page::MAX_VALUE {
        tracing::warn!(via, bytes = body.len(), "page state refused: over 1 MiB");
        return (StatusCode::PAYLOAD_TOO_LARGE, "the value is over 1 MiB").into_response();
    }
    match serde_json::from_slice(&body) {
        Ok(value) => match page.set(key, value) {
            Ok(()) => StatusCode::NO_CONTENT.into_response(),
            Err(why) => {
                tracing::warn!(via, %why, "page state refused");
                (StatusCode::INSUFFICIENT_STORAGE, why).into_response()
            }
        },
        Err(e) => {
            tracing::warn!(via, error = %e, "page state refused: not JSON");
            (
                StatusCode::BAD_REQUEST,
                format!("the body is not JSON: {e}"),
            )
                .into_response()
        }
    }
}

/// `POST /artifacts/<pane>/.wheel/submit`: a page's Send. The body is one JSON object; the reply
/// says what each delivery the artifact's entry asks for did (see `submit.rs`).
async fn page_submit(
    State(state): State<Arc<AppState>>,
    PageCall { pane, via, .. }: PageCall,
    body: axum::body::Bytes,
) -> Response {
    if body.len() > crate::page::MAX_VALUE {
        return (StatusCode::PAYLOAD_TOO_LARGE, "the value is over 1 MiB").into_response();
    }
    let value: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("the body is not JSON: {e}"),
            )
                .into_response()
        }
    };
    match state.page_submit(&pane, value).await {
        Ok(delivered) => axum::Json(delivered).into_response(),
        Err(why) => {
            tracing::warn!(via, %why, "page send refused");
            (StatusCode::BAD_REQUEST, why).into_response()
        }
    }
}

/// The one artifact, in machine scope, whose page may post `.wheel/review-flag`.
const REVIEW_ARTIFACT: &str = "usage-review";

/// What `POST .wheel/review-flag` takes: a verdict on one suggestion of the nightly usage review.
#[derive(serde::Deserialize)]
struct ReviewFlag {
    id: String,
    verdict: String,
    note: Option<String>,
}

/// `POST /artifacts/<pane>/.wheel/review-flag`: a page marks a usage-review suggestion `good` or
/// `bad` (`{id, verdict, note?}`). The daemon journals it as `kind=review.flag`.
async fn page_review_flag(
    State(state): State<Arc<AppState>>,
    PageCall { pane, via, .. }: PageCall,
    body: axum::body::Bytes,
) -> Response {
    // A project's artifact, or any page an agent writes, could otherwise pass its own verdicts
    // off as the person's: only the machine's usage-review page may flag.
    let shown = state.page_artifact(&pane);
    let is_review = shown.as_ref().is_some_and(|(a, cwd)| {
        a.scope() == wheel_proto::ArtifactScope::Machine
            && a.name() == REVIEW_ARTIFACT
            && state.artifact_entry(a, cwd).is_ok_and(|entry| entry.is_some())
    });
    if !is_review {
        let shown = shown.map(|(a, _)| format!("{:?} {}", a.scope(), a.name())).unwrap_or_default();
        tracing::warn!(via, shown, "review flag refused: not the machine's usage-review page");
        return (
            StatusCode::FORBIDDEN,
            "only the machine's usage-review artifact may flag a suggestion",
        )
            .into_response();
    }
    let flag: ReviewFlag = match serde_json::from_slice(&body) {
        Ok(flag) => flag,
        Err(e) => {
            tracing::warn!(via, error = %e, "review flag refused");
            return (
                StatusCode::BAD_REQUEST,
                format!("the body is not {{id, verdict, note}}: {e}"),
            )
                .into_response();
        }
    };
    let id = flag.id.as_str();
    if id.trim().is_empty() || id.len() > 200 || !matches!(flag.verdict.as_str(), "good" | "bad") {
        tracing::warn!(via, id, verdict = %flag.verdict, "review flag refused");
        return (
            StatusCode::BAD_REQUEST,
            "id must be 1 to 200 bytes and verdict good or bad",
        )
            .into_response();
    }
    tracing::info!(via, id, verdict = %flag.verdict, note = flag.note.as_deref().unwrap_or(""), "review flag");
    state
        .logship
        .review_flag(&pane, id, &flag.verdict, flag.note.as_deref());
    StatusCode::NO_CONTENT.into_response()
}

/// `POST /artifacts/<pane>/.wheel/run`: a page asks the daemon to run a shell command in a
/// directory (`{command, cwd, env}`). The reply says it started (`page_run.rs`).
async fn page_run(
    State(state): State<Arc<AppState>>,
    PageCall { pane, via, .. }: PageCall,
    body: axum::body::Bytes,
) -> Response {
    if body.len() > crate::page::MAX_VALUE {
        return (StatusCode::PAYLOAD_TOO_LARGE, "the request is over 1 MiB").into_response();
    }
    let req: crate::page_run::PageRun = match serde_json::from_slice(&body) {
        Ok(req) => req,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("the body is not {{command, cwd, env}}: {e}"),
            )
                .into_response()
        }
    };
    match state.page_run(&pane, req).await {
        Ok(started) => axum::Json(started).into_response(),
        Err(why) => {
            tracing::warn!(via, %why, "page run refused");
            (StatusCode::BAD_REQUEST, why).into_response()
        }
    }
}

/// `POST /artifacts/<pane>/.wheel/open`: a page asks for the file at `{path}` in its folder to
/// open in a new browser pane (`page_open.rs`). The reply names the pane; 415 says the file can run
/// script and opens only in the page's own pane.
async fn page_open(
    State(state): State<Arc<AppState>>,
    PageCall { pane, via, .. }: PageCall,
    body: axum::body::Bytes,
) -> Response {
    if body.len() > crate::page::MAX_VALUE {
        return (StatusCode::PAYLOAD_TOO_LARGE, "the request is over 1 MiB").into_response();
    }
    let req: crate::page_open::PageOpen = match serde_json::from_slice(&body) {
        Ok(req) => req,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, format!("the body is not {{path}}: {e}")).into_response()
        }
    };
    match state.page_open(&pane, &req.path).await {
        Ok(opened) => {
            tracing::info!(via, path = %req.path, pane = %opened, "file link opened in a browser pane");
            axum::Json(serde_json::json!({ "pane": opened })).into_response()
        }
        Err(crate::page_open::Refused::Script(why)) => {
            tracing::info!(via, path = %req.path, %why, "file link left to the page");
            (StatusCode::UNSUPPORTED_MEDIA_TYPE, why).into_response()
        }
        Err(crate::page_open::Refused::Other(why)) => {
            tracing::warn!(via, path = %req.path, %why, "file link refused");
            (StatusCode::BAD_REQUEST, why).into_response()
        }
    }
}

/// `GET /artifacts/<pane>/.wheel/events`: a server-sent-events stream of the values pushed with
/// `wheel artifact data`, the latest first.
async fn page_events(
    State(state): State<Arc<AppState>>,
    Extension(listener): Extension<Listener>,
    UrlPath(pane): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let via = format!("artifacts {pane}/.wheel/events");
    let page = match page_for(&state, listener, &pane, &via, &headers) {
        Ok(page) => page,
        Err(r) => return r.into_response(),
    };
    tracing::debug!(via, "page event stream opened");
    // `seen` starts at 0, so a page that loads after a push gets the latest value at once.
    let rx = page.subscribe();
    let stream = futures_util::stream::unfold(
        (page, rx, 0u64, true, via),
        |(page, mut rx, seen, first, via)| async move {
            if first {
                return Some((
                    Ok::<_, std::convert::Infallible>(axum::body::Bytes::from("retry: 1000\n\n")),
                    (page, rx, seen, false, via),
                ));
            }
            loop {
                if let Some((seq, value)) = page.data_after(seen) {
                    let frame = format!("data: {value}\n\n");
                    return Some((Ok(frame.into()), (page, rx, seq, false, via)));
                }
                // A comment now and then, so a closed page is noticed and its stream dropped.
                if tokio::time::timeout(Duration::from_secs(15), rx.changed())
                    .await
                    .is_err()
                {
                    return Some((Ok(": keep-alive\n\n".into()), (page, rx, seen, false, via)));
                }
            }
        },
    );
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/event-stream"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}

/// A request under `/artifacts/<mirror>/` goes to the same path under the mirror's source, so a
/// mirror of a web pane shows the source's page and talks to its page channel: the mirror holds
/// no page of its own.
pub(crate) async fn mirror_to_source(
    State(state): State<Arc<AppState>>,
    mut req: axum::extract::Request,
) -> axum::extract::Request {
    let Some((pane, rest)) = req.uri().path().strip_prefix("/artifacts/").and_then(|p| p.split_once('/')) else {
        return req;
    };
    let source = {
        let spaces = state.spaces.lock().unwrap();
        match wheel_proto::shown_pane(&spaces.spaces, pane) {
            Some((source, _)) if source != pane => source.to_owned(),
            _ => return req,
        }
    };
    let query = req.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
    let mut parts = req.uri().clone().into_parts();
    match format!("/artifacts/{source}/{rest}{query}").parse() {
        Ok(path) => {
            parts.path_and_query = Some(path);
            if let Ok(uri) = axum::http::Uri::from_parts(parts) {
                *req.uri_mut() = uri;
            }
        }
        Err(e) => tracing::warn!(%pane, %source, error = %e, "mirror path did not parse"),
    }
    req
}

/// `GET /artifacts/<pane>/<path>`: a file from web pane `pane`'s artifact folder, or from the
/// pane's own data directory for a path under `data/`.
pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/artifacts/{pane}/.wheel/{name}", get(page_file))
        .route("/artifacts/{pane}/.wheel/agents", get(page_agents))
        .route("/artifacts/{pane}/.wheel/agent", post(page_agent))
        .route("/artifacts/{pane}/.wheel/open", post(page_open))
        .route("/artifacts/{pane}/.wheel/events", get(page_events))
        .route("/artifacts/{pane}/.wheel/state/{key}", put(page_state))
        .route("/artifacts/{pane}/.wheel/submit", post(page_submit))
        .route("/artifacts/{pane}/.wheel/run", post(page_run))
        .route(
            "/artifacts/{pane}/.wheel/review-flag",
            post(page_review_flag),
        )
        .route("/artifacts/{pane}/", any(artifact))
        .route("/artifacts/{pane}/{*path}", any(artifact))
        .route("/loopback/{port}", any(loopback))
        .route("/loopback/{port}/", any(loopback))
        .route("/loopback/{port}/{*path}", any(loopback))
        .with_state(state)
}

/// The header a `/loopback/<port>/` request names the origin of the page that made it in.
const PAGE_ORIGIN: &str = "wheel-page-origin";
/// The header a `/loopback/<port>/` request names the loopback host its page asked for in
/// (`localhost`, `127.0.0.1`), which the program sees in `Host` with the port.
const PAGE_HOST: &str = "wheel-page-host";

/// `/loopback/<port>/<path>`: `/<path>` on this machine's loopback at `<port>`, for a client that
/// draws a browser pane's `http://localhost:<port>` page itself, such as a phone (ADR-0005). Only
/// a port some browser pane is on is reached. The token comes in a header, as for any other
/// request, and goes no further; the program sees the request as its own, with redirects to its
/// own paths kept under `/loopback/<port>`. The origin of the page that asked, as the Mac names it
/// (`http://localhost:5173`), comes in `PAGE_ORIGIN` and reaches the program as `Origin`, and the
/// host the page named comes in `PAGE_HOST` and reaches it as `Host`, so a page's request arrives as
/// the Mac's browser would send it. An origin is refused unless a browser pane's home is on its port.
async fn loopback(
    State(state): State<Arc<AppState>>,
    Extension(listener): Extension<Listener>,
    UrlPath(params): UrlPath<HashMap<String, String>>,
    mut req: axum::extract::Request,
) -> Response {
    let raw = params.get("port").map(String::as_str).unwrap_or_default();
    let via = format!("loopback {raw}");
    let caller = match authorize(&state, listener, &via, None, req.headers(), None) {
        Ok(caller) => caller,
        Err(status) => return status.into_response(),
    };
    let Some(port) = raw
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0 && p.to_string() == raw)
    else {
        tracing::warn!(via, ?caller, "loopback refused: not a port");
        return (StatusCode::NOT_FOUND, "not a port").into_response();
    };
    if !state.browser_on_loopback(port) {
        tracing::warn!(via, ?caller, port, "loopback refused: no browser pane is on this port");
        return (
            StatusCode::FORBIDDEN,
            format!("no browser pane is on localhost:{port}"),
        )
            .into_response();
    }
    if req.headers().get_all(PAGE_ORIGIN).iter().count() > 1
        || req.headers().get_all(PAGE_HOST).iter().count() > 1
    {
        tracing::warn!(via, ?caller, "loopback refused: more than one page origin or host");
        return (StatusCode::BAD_REQUEST, "more than one page origin or host").into_response();
    }
    // `remove` takes every copy of a header out.
    let origin = req.headers_mut().remove(PAGE_ORIGIN);
    if let Some(origin) = &origin {
        let Some(at) = origin
            .to_str()
            .ok()
            .and_then(crate::proxy::loopback_origin_port)
        else {
            tracing::warn!(via, ?caller, ?origin, "loopback refused: the page origin is not on the loopback");
            return (StatusCode::BAD_REQUEST, "the page origin is not on the loopback").into_response();
        };
        if !state.browser_on_loopback(at) {
            tracing::warn!(via, ?caller, ?origin, "loopback refused: no browser pane is on the page origin's port");
            return (
                StatusCode::FORBIDDEN,
                format!("no browser pane is on the page origin's port {at}"),
            )
                .into_response();
        }
    }
    let host = match req.headers_mut().remove(PAGE_HOST) {
        None => None,
        Some(named) => match named
            .to_str()
            .ok()
            .and_then(|h| crate::proxy::loopback_host(h, port))
            .and_then(|h| HeaderValue::from_str(&h).ok())
        {
            Some(host) => Some(host),
            None => {
                tracing::warn!(via, ?caller, ?named, "loopback refused: the page host is not the loopback");
                return (StatusCode::BAD_REQUEST, "the page host is not the loopback").into_response();
            }
        },
    };
    let (method, path) = (req.method().clone(), req.uri().path().to_string());
    let prefix = format!("/loopback/{port}");
    let label = format!("loopback:{port}");
    let query = crate::proxy::program_query(req.uri());
    let resp = match crate::proxy::forward_port(port, &prefix, query, &label, COOKIE, origin, host, req).await {
        Ok(resp) => resp,
        Err(down) => {
            let why = match down {
                crate::proxy::Down::Refused(e) => format!("nothing accepted a connection: {e}"),
                crate::proxy::Down::NoAnswer(e) => format!("it did not answer: {e}"),
            };
            tracing::info!(via, ?caller, port, %why, "loopback: port down");
            return (
                StatusCode::BAD_GATEWAY,
                [
                    (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                format!("localhost:{port} on the Mac: {why}"),
            )
                .into_response();
        }
    };
    tracing::info!(?caller, port, %method, path, status = resp.status().as_u16(), "loopback forwarded");
    resp
}

/// The file the folder `name` under `root` serves for `path` — `index.html` for a folder — or None
/// when it does not exist, would leave `root` (a `..`, an absolute path, a symlink pointing
/// outside — the named folder turned into one included), or is hidden (a name starting with `.`,
/// such as `.git` or `.env`, here or behind a symlink).
///
/// Staying inside the root is the whole rule, written once, and both of a pane's roots come through
/// here: the real folder holding the artifact's page, with no name under it, and the pane's own
/// directory under the instance's `panes`. A link inside the folder that points out of it serves
/// nothing, so a page reads what is beside and below it and nothing else (ADR-0003).
pub(crate) fn resolve(root: &Path, name: &str, path: &str) -> Option<PathBuf> {
    let rel = Path::new(name).join(path);
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let mut file = root.join(rel).canonicalize().ok()?;
    if file.is_dir() {
        file = file.join("index.html");
    }
    (file.starts_with(&root) && !hidden(&root, &file) && file.is_file()).then_some(file)
}

/// The names of the files directly in a post's folder, sorted: no folder, no hidden name, and no
/// link that leaves the folder.
fn post_files(root: &Path) -> Vec<String> {
    let Ok(real) = root.canonicalize() else {
        return vec![];
    };
    let mut names: Vec<String> = std::fs::read_dir(&real)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let file = entry.path().canonicalize().ok()?;
            (!name.starts_with('.') && file.is_file() && file.starts_with(&real)).then_some(name)
        })
        .collect();
    names.sort();
    names
}

/// Whether `path` under the folder `name` of `root` names a folder rather than a file.
fn is_folder(root: &Path, name: &str, path: &str) -> bool {
    root.canonicalize()
        .map(|root| root.join(name).join(path).is_dir())
        .unwrap_or(false)
}

pub(crate) fn cookie_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

/// The token in the query of a request for `pane`. A plugin's page may name a parameter of
/// its own `token`, so there it is the one whose value wheeld gave out, whatever else came with it.
fn from_query_token<'a>(state: &AppState, pane: &str, query: &'a [(String, String)]) -> Option<&'a str> {
    let mut tokens = query.iter().filter(|(name, _)| name == "token").map(|(_, value)| value.as_str());
    if state.shows_plugin_page(pane) {
        tokens.find(|token| state.is_wheel_token(pane, token) || state.renders(pane, token))
    } else {
        tokens.next_back()
    }
}

/// Check a request to a pane's URLs: the page's own requests may carry an Origin, and only the
/// daemon's own is let through (`/ws` still refuses any, so a page cannot reach a shell or an
/// agent); then the token, from the query, a bearer header or the cookie. A pane's URLs also take
/// that page's own token, and refuse a process of any other pane (ADR-0084).
fn authorize(
    state: &AppState,
    listener: Listener,
    via: &str,
    pane: Option<&str>,
    headers: &HeaderMap,
    from_query: Option<&str>,
) -> Result<crate::server::Caller, StatusCode> {
    if let Some(origin) = headers.get(header::ORIGIN) {
        let own = headers
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .map(|h| match listener {
                Listener::Tailnet(_) => format!("https://{h}"),
                _ => format!("http://{h}"),
            });
        if origin.to_str().ok() != own.as_deref() {
            tracing::warn!(via, ?origin, "refused: browser origin");
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let token = from_query.or(bearer).or_else(|| cookie_token(headers));
    if listener == Listener::Local && pane.zip(token).is_some_and(|(pane, token)| state.renders(pane, token)) {
        return Ok(crate::server::Caller::Local);
    }
    if let Some(caller) = pane.zip(token).and_then(|(pane, token)| state.page_caller(pane, token, listener)) {
        return Ok(caller);
    }
    let caller = state.check_token(via, token, listener)?;
    if let crate::server::Caller::Child(child) = &caller {
        // `/loopback/` carries a browser pane's page to a paired phone, which no child is.
        let refused = match pane {
            Some(pane) => state.child_may_be(child, pane).err(),
            None => Some("a child's token opens no loopback port".to_string()),
        };
        if let Some(why) = refused {
            tracing::warn!(via, %why, "refused: a child's token");
            return Err(StatusCode::FORBIDDEN);
        }
    }
    Ok(caller)
}

/// A token in the URL is traded for a cookie only this pane's address gets, and the page loads
/// again from its address without it, so no script in the page reads the token off its URL. The
/// cookie holds the page's own token, never the caller's: a browser sends a cookie to every port
/// of its host. A render's token already opens this pane alone and ends with the render.
fn token_for_cookie(state: &AppState, via: &str, pane: &str, token: &str, caller: &crate::server::Caller, uri: &Uri) -> Response {
    let token = match state.renders(pane, token) {
        true => token.to_string(),
        false => state.page_token(pane, caller),
    };
    let cookie = format!("{COOKIE}={token}; Path=/artifacts/{pane}/; HttpOnly; SameSite=Strict");
    let (Ok(cookie), Ok(location)) = (
        HeaderValue::from_str(&cookie),
        HeaderValue::from_str(uri.path()),
    ) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    tracing::info!(via, "artifact token traded for a cookie");
    (
        StatusCode::SEE_OTHER,
        [
            (header::SET_COOKIE, cookie),
            (header::LOCATION, location),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
    )
        .into_response()
}

async fn artifact(
    State(state): State<Arc<AppState>>,
    Extension(listener): Extension<Listener>,
    UrlPath(params): UrlPath<HashMap<String, String>>,
    Query(query): Query<Vec<(String, String)>>,
    req: axum::extract::Request,
) -> Response {
    let (uri, headers) = (req.uri().clone(), req.headers().clone());
    let pane = params.get("pane").map(String::as_str).unwrap_or_default();
    let path = params.get("path").map(String::as_str).unwrap_or_default();
    let via = format!("artifacts {pane}/{path}");
    let from_query = from_query_token(&state, pane, &query);
    let caller = match authorize(&state, listener, &via, Some(pane), &headers, from_query) {
        Ok(caller) => caller,
        Err(status) => return status.into_response(),
    };
    let asked = pane.to_string();
    let reader = state.clone();
    // Reading manifests can stall on a guarded or synced volume.
    if let Ok(Some(page)) = tokio::task::spawn_blocking(move || reader.plugin_page(&asked)).await {
        if let Some(token) = from_query {
            return token_for_cookie(&state, &via, pane, token, &caller, &uri);
        }
        return crate::plugin_pages::serve(&state, pane, path, &via, COOKIE, page, req).await;
    }
    if req.method() != axum::http::Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let serve = match state.serve(pane, path) {
        None => {
            tracing::warn!(via, "artifact refused: no web pane {pane}");
            return (StatusCode::NOT_FOUND, format!("no web pane {pane}")).into_response();
        }
        Some(Err(why)) => {
            tracing::warn!(via, %why, "artifact not found: its page is not anywhere");
            return (StatusCode::NOT_FOUND, "not found").into_response();
        }
        Some(Ok(serve)) => serve,
    };
    if let Some(token) = from_query {
        return token_for_cookie(&state, &via, pane, token, &caller, &uri);
    }
    let Serve {
        base,
        root,
        name,
        path,
        post,
    } = serve;
    if !inside(&root, &base) {
        tracing::warn!(via, root = %root.display(), base = %base.display(), "artifact refused: the root leads out of its directory");
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    if post && path.is_empty() {
        let files = post_files(&root);
        tracing::debug!(via, count = files.len(), "post folder listed");
        return (
            [
                (header::CONTENT_TYPE, "application/json".to_string()),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            serde_json::to_string(&files).unwrap_or_else(|_| "[]".to_string()),
        )
            .into_response();
    }
    let Some(file) = resolve(&root, &name, &path) else {
        tracing::warn!(via, dir = %root.join(&name).display(), "artifact not found, or outside the pane's folder");
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    // A page in a folder resolves its relative URLs against the address it was loaded from, so a
    // folder asked for without its trailing slash goes to the address with one.
    if let Some(redirect) = to_folder(&via, &uri, &root, &name, &path) {
        return redirect;
    }
    let mut response = serve_file(&via, &file, &headers, req).await;
    honour_opt_out(&mut response, &file);
    response
}

/// The redirect to its trailing slash for an address that names a folder without one.
pub(crate) fn to_folder(via: &str, uri: &Uri, root: &Path, name: &str, path: &str) -> Option<Response> {
    if uri.path().ends_with('/') || !is_folder(root, name, path) {
        return None;
    }
    let query = uri.query().map(|q| format!("?{q}")).unwrap_or_default();
    let Ok(location) = HeaderValue::from_str(&format!("{}/{query}", uri.path())) else {
        return Some(StatusCode::BAD_REQUEST.into_response());
    };
    tracing::info!(via, ?location, "artifact folder redirected to its trailing slash");
    let headers = [(header::LOCATION, location), (header::CACHE_CONTROL, HeaderValue::from_static("no-store"))];
    Some((StatusCode::PERMANENT_REDIRECT, headers).into_response())
}

/// The bytes of `file`, whole or the `Range` asked for, tagged with its version. A request whose
/// `If-None-Match` names that version is answered 304 with no body, so an unchanged file is not
/// sent again.
pub(crate) async fn serve_file(
    via: &str,
    file: &std::path::Path,
    headers: &HeaderMap,
    req: axum::extract::Request,
) -> Response {
    let tag = std::fs::metadata(file).ok().map(|m| etag(&m));
    if let Some(tag) = &tag {
        if matches_none(headers, tag) {
            tracing::debug!(via, file = %file.display(), "file unchanged: 304");
            return (
                StatusCode::NOT_MODIFIED,
                [
                    (header::ETAG, tag.clone()),
                    (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
                ],
            )
                .into_response();
        }
    }
    let mut req = req;
    validate_by_tag(req.headers_mut(), tag.as_ref());
    // ServeFile answers a `Range` with 206 and only those bytes: a video player loads its file in
    // ranges, and a whole file for each range has it fetch the file over and over.
    let served = match ServeFile::new(file).try_call(req).await {
        Ok(served) => served,
        Err(e) => {
            tracing::warn!(via, file = %file.display(), error = %e, "file read failed");
            return (StatusCode::NOT_FOUND, "not found").into_response();
        }
    };
    let status = served.status();
    if status == StatusCode::NOT_FOUND {
        tracing::warn!(via, file = %file.display(), "file read failed: not found");
    }
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    tracing::debug!(via, file = %file.display(), status = status.as_u16(), range, "file served");
    let mut response = served.map(axum::body::Body::new);
    let out = response.headers_mut();
    // `no-cache` keeps a copy but asks again on every use, so a changed file is never shown stale.
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if let Some(tag) = tag.filter(|_| status.is_success()) {
        out.insert(header::ETAG, tag);
    }
    // Every file wheeld serves from its own origin, a page's or not: script in one could use a
    // page's cookie. A 304 has no type and keeps the policy the kept copy came with.
    add_content_policy(&mut response);
    response
}

/// A file's version, from its length, modification time to the nanosecond and inode: a rewrite
/// or a rename onto the name changes it, where `Last-Modified` alone misses a rewrite within the
/// same second.
pub(crate) fn etag(meta: &std::fs::Metadata) -> HeaderValue {
    use std::os::unix::fs::MetadataExt;
    let tag = format!(
        "\"{:x}-{:x}.{:x}-{:x}\"",
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ino()
    );
    HeaderValue::from_str(&tag).unwrap_or_else(|_| HeaderValue::from_static("\"\""))
}

/// Whether `If-None-Match` in `headers` names `tag` (weakly, as RFC 9110 compares it for a GET).
fn matches_none(headers: &HeaderMap, tag: &HeaderValue) -> bool {
    let Ok(tag) = tag.to_str() else { return false };
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|t| t.trim().trim_start_matches("W/"))
        .any(|t| t == "*" || t == tag)
}

/// Leave `tag` the only validator ServeFile weighs: it compares dates to the second, so a file
/// rewritten within a second of the copy a client holds would be answered 304. A `Range` sent
/// `If-Range` an older version is dropped, so the whole new file comes back.
fn validate_by_tag(headers: &mut HeaderMap, tag: Option<&HeaderValue>) {
    headers.remove(header::IF_NONE_MATCH);
    headers.remove(header::IF_MODIFIED_SINCE);
    headers.remove(header::IF_UNMODIFIED_SINCE);
    if let Some(asked) = headers.remove(header::IF_RANGE) {
        if tag != Some(&asked) {
            headers.remove(header::RANGE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_stays_inside_the_scopes_root() {
        let root = crate::test_support::scratch();
        std::fs::create_dir_all(root.join("site/sub")).unwrap();
        std::fs::write(root.join("site/index.html"), "top").unwrap();
        std::fs::write(root.join("site/sub/index.html"), "sub").unwrap();
        let at = root.canonicalize().unwrap().join("site");
        assert_eq!(resolve(&root, "site", ""), Some(at.join("index.html")));
        assert_eq!(
            resolve(&root, "site", "sub/"),
            Some(at.join("sub/index.html"))
        );
        assert_eq!(
            resolve(&root, "site", "sub"),
            Some(at.join("sub/index.html"))
        );
        assert!(is_folder(&root, "site", "sub"), "a folder");
        assert!(!is_folder(&root, "site", "index.html"), "a file");
        assert!(!is_folder(&root, "site", "missing"), "nothing");
        assert_eq!(resolve(&root, "site", "missing.html"), None);
        assert_eq!(resolve(&root, "site", "../index.html"), None);
        assert_eq!(resolve(&root, "site", "sub/../../etc/passwd"), None);
        assert_eq!(resolve(&root, "site", "/etc/passwd"), None);
        std::fs::write(root.join("site/.env"), "SECRET=1").unwrap();
        assert_eq!(resolve(&root, "site", ".env"), None, "a hidden file");
        std::os::unix::fs::symlink(root.join("site/.env"), root.join("site/env")).unwrap();
        assert_eq!(
            resolve(&root, "site", "env"),
            None,
            "a symlink to a hidden file"
        );
        std::os::unix::fs::symlink("/etc/hosts", root.join("site/out")).unwrap();
        assert_eq!(
            resolve(&root, "site", "out"),
            None,
            "a symlink out of the root"
        );
        // The artifact's own folder is one more name under the root, so a repo that ships its
        // `.wheel/artifacts/<name>` as a symlink to somewhere else serves nothing.
        std::os::unix::fs::symlink("/etc", root.join("linked")).unwrap();
        assert_eq!(
            resolve(&root, "linked", "hosts"),
            None,
            "an artifact folder symlinked out of its root"
        );
        // A folder missing altogether is not an error either, just nothing to serve.
        assert_eq!(resolve(&root, "gone", "index.html"), None);
    }

    #[test]
    fn a_root_symlinked_out_of_its_base_is_refused() {
        let base = crate::test_support::scratch();
        std::fs::create_dir_all(base.join(".wheel")).unwrap();
        std::fs::create_dir_all(base.join("real/x")).unwrap();
        let root = base.join(".wheel/artifacts");
        assert!(!inside(&root, &base), "a root not made yet");
        std::os::unix::fs::symlink("/etc", &root).unwrap();
        assert!(!inside(&root, &base), "a root that is a symlink out");
        std::fs::remove_file(&root).unwrap();
        std::os::unix::fs::symlink(base.join("real"), &root).unwrap();
        assert!(inside(&root, &base), "a symlink that stays inside");
    }

    /// Which paths the reserved prefix claims. Everything the prefix claims is resolved under the
    /// pane's own directory, so an artifact's own `data/` — which the entry reader reports as a
    /// problem — is never reachable, and a `database/` in the artifact still is.
    #[test]
    fn the_data_prefix_claims_exactly_its_own_paths() {
        assert_eq!(under_data("data"), Some(""), "the directory itself");
        assert_eq!(under_data("data/"), Some(""));
        assert_eq!(under_data("data/rows.json"), Some("rows.json"));
        assert_eq!(under_data("data/sub/rows.json"), Some("sub/rows.json"));
        // Refused by `resolve` once dispatched here, not by a check of its own.
        assert_eq!(
            under_data("data/../../etc/passwd"),
            Some("../../etc/passwd")
        );
        assert_eq!(under_data("database/rows.json"), None, "a longer name");
        assert_eq!(under_data("index.html"), None);
        assert_eq!(under_data(""), None);
        assert_eq!(under_data("sub/data/rows.json"), None, "not at the front");
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use wheel_proto::ServerMsg;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A watcher that refuses `watch` while `refuse` is set and otherwise is the platform's own.
    /// The platform never refuses a folder that exists, so this is the only way to reach the retry.
    struct Refusing {
        inner: notify::RecommendedWatcher,
        refuse: Arc<AtomicBool>,
    }

    impl Watcher for Refusing {
        fn new<F: notify::EventHandler>(_: F, _: notify::Config) -> notify::Result<Self> {
            Err(notify::Error::generic("built by the test, not by notify"))
        }
        fn watch(&mut self, path: &Path, mode: RecursiveMode) -> notify::Result<()> {
            if self.refuse.load(Ordering::SeqCst) {
                return Err(notify::Error::generic("refused by the test"));
            }
            self.inner.watch(path, mode)
        }
        fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
            self.inner.unwatch(path)
        }
        fn configure(&mut self, config: notify::Config) -> notify::Result<bool> {
            self.inner.configure(config)
        }
        fn kind() -> notify::WatcherKind {
            notify::RecommendedWatcher::kind()
        }
    }

    #[tokio::test]
    async fn a_refused_watch_is_retried_and_reloads_the_page_once_set() {
        let tmp = crate::test_support::scratch();
        let base = tmp.canonicalize().unwrap();
        let folder = base.join("site");
        std::fs::create_dir_all(&folder).unwrap();

        let state = AppState::new(String::new(), "t".into(), base.join("inst"), PathBuf::new());
        let mut events = state.global.subscribe();
        let (tx, rx) = mpsc::unbounded_channel::<notify::Event>();
        let refuse = Arc::new(AtomicBool::new(true));
        let inner = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
            if let Ok(e) = e {
                let _ = tx.send(e);
            }
        })
        .unwrap();
        let watcher = Refusing {
            inner,
            refuse: refuse.clone(),
        };
        let artifact = ArtifactRef::new(wheel_proto::ArtifactScope::Project, "site").unwrap();
        let watch = state.run_watch(
            watcher,
            rx,
            "p1",
            &artifact,
            WatchRole::Artifact,
            Folder {
                dir: folder.display().to_string(),
                follow: None,
            },
        );
        state
            .watchers
            .lock()
            .unwrap()
            .insert("p1".into(), vec![watch]);

        let row = state.watches().remove(0);
        assert_eq!(row.watching, None, "refused: status reports no watch");
        assert!(!row.waiting);

        // Two retry periods with the watch still refused: no reload, still not watching.
        tokio::time::pause();
        tokio::time::advance(RETRY * 2).await;
        assert!(events.try_recv().is_err(), "nothing reloads while refused");
        assert_eq!(state.watches()[0].watching, None);

        refuse.store(false, Ordering::SeqCst);
        tokio::time::advance(RETRY * 2).await;
        tokio::time::resume();
        let msg = events
            .recv()
            .await
            .expect("a retry reloads once the watch is set");
        assert!(matches!(msg, ServerMsg::PaneReload { pane, .. } if pane == "p1"));
        let row = state.watches().remove(0);
        assert_eq!(row.watching, Some(folder.display().to_string()));

        // The watch works after the retry: a write reloads the page again.
        std::fs::write(folder.join("index.html"), "hi").unwrap();
        let msg = events
            .recv()
            .await
            .expect("a write reloads");
        assert!(matches!(msg, ServerMsg::PaneReload { pane, .. } if pane == "p1"));

        state.watchers.lock().unwrap().clear();
    }
}

#[cfg(test)]
mod reload_tests {
    use super::*;
    use wheel_proto::ServerMsg;

    /// A watch the system never reports to: each test sends the events itself.
    struct Silent;

    impl Watcher for Silent {
        fn new<F: notify::EventHandler>(_: F, _: notify::Config) -> notify::Result<Self> {
            Ok(Silent)
        }
        fn watch(&mut self, _: &Path, _: RecursiveMode) -> notify::Result<()> {
            Ok(())
        }
        fn unwatch(&mut self, _: &Path) -> notify::Result<()> {
            Ok(())
        }
        fn kind() -> notify::WatcherKind {
            notify::WatcherKind::NullWatcher
        }
    }

    struct Watching {
        folder: PathBuf,
        tx: mpsc::UnboundedSender<notify::Event>,
        messages: tokio::sync::broadcast::Receiver<ServerMsg>,
        _watch: Watch,
        /// The watch reloads through it.
        _state: Arc<AppState>,
        _tmp: crate::test_support::Scratch,
    }

    impl Watching {
        /// A watch of a folder holding `files`, written before the page was shown.
        fn of(role: WatchRole, files: &[(&str, &str)]) -> Watching {
            let tmp = crate::test_support::scratch();
            let base = tmp.canonicalize().unwrap();
            let folder = base.join("site");
            std::fs::create_dir_all(&folder).unwrap();
            for (name, body) in files {
                let file = folder.join(name);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, body).unwrap();
            }
            std::thread::sleep(Seen::CLOCK_SLACK * 3);
            let state = AppState::new(String::new(), "t".into(), base.join("inst"), PathBuf::new());
            let messages = state.global.subscribe();
            let (tx, rx) = mpsc::unbounded_channel();
            let artifact = ArtifactRef::new(wheel_proto::ArtifactScope::Project, "site").unwrap();
            let dir = folder.display().to_string();
            let _watch = state.run_watch(Silent, rx, "p1", &artifact, role, Folder { dir, follow: None });
            Watching { folder, tx, messages, _watch, _state: state, _tmp: tmp }
        }

        /// Send one batch of events on `names` ("" is the folder) and say whether it reloaded.
        /// Time is paused, so the sleep ends only once the watch has nothing left to do.
        async fn reloads(&mut self, names: &[&str], rescan: bool) -> bool {
            for name in names {
                let path = match *name {
                    "" => self.folder.clone(),
                    name => self.folder.join(name),
                };
                let mut event = notify::Event::new(EventKind::Other).add_path(path);
                if rescan {
                    event = event.set_flag(notify::event::Flag::Rescan);
                }
                self.tx.send(event).unwrap();
            }
            tokio::time::sleep(SETTLE_MOST * 2).await;
            let mut reloaded = false;
            while self.messages.try_recv().is_ok() {
                reloaded = true;
            }
            reloaded
        }

        fn write(&self, name: &str, body: &str) {
            std::fs::write(self.folder.join(name), body).unwrap();
        }
    }

    /// A folder with more files than are kept has one digest until a file changes, the last included.
    #[test]
    fn a_folder_past_the_most_files_kept_has_a_digest_that_holds() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..Seen::MOST + 10 {
            std::fs::write(dir.path().join(format!("{i:05}")), "one").unwrap();
        }
        let target = Target::of(dir.path()).unwrap();
        let read = || Seen::of(&target, WatchRole::Artifact, None).digest();
        let first = read();
        assert_eq!(read(), first);
        std::fs::write(dir.path().join(format!("{:05}", Seen::MOST + 9)), "three").unwrap();
        assert_ne!(read(), first);
    }

    #[tokio::test(start_paused = true)]
    async fn a_rescan_reloads_only_for_what_differs_and_forgets_nothing() {
        let mut w = Watching::of(WatchRole::Data, &[("rows.json", "1"), ("deep/a", "a")]);
        assert!(!w.reloads(&[""], true).await, "a rescan of an unchanged folder");
        w.write("rows.json", "1");
        assert!(!w.reloads(&["rows.json"], false).await, "the same bytes after a rescan");
        w.write("rows.json", "2");
        assert!(w.reloads(&[""], true).await, "a change the dropped events hid");
        std::fs::remove_file(w.folder.join("deep/a")).unwrap();
        assert!(w.reloads(&["deep"], true).await, "a file gone from a rescanned folder");
        assert!(!w.reloads(&[""], true).await);
    }

    #[tokio::test(start_paused = true)]
    async fn a_batch_ending_while_the_temporary_file_exists_reloads_nothing() {
        let mut w = Watching::of(WatchRole::Data, &[("rows.json", "1")]);
        w.write("rows.json.tmp", "1");
        assert!(!w.reloads(&["rows.json.tmp"], false).await, "the temporary file alone");
        std::fs::rename(w.folder.join("rows.json.tmp"), w.folder.join("rows.json")).unwrap();
        assert!(!w.reloads(&["rows.json.tmp", "rows.json"], false).await, "renamed, same bytes");
        w.write("rows.json.tmp", "2");
        std::fs::rename(w.folder.join("rows.json.tmp"), w.folder.join("rows.json")).unwrap();
        assert!(w.reloads(&["rows.json"], false).await, "renamed, new bytes");
    }

    #[tokio::test(start_paused = true)]
    async fn an_artifacts_own_data_folder_reloads_nothing() {
        let mut w = Watching::of(WatchRole::Artifact, &[("index.html", "1")]);
        std::fs::create_dir(w.folder.join("data")).unwrap();
        w.write("data/rows.json", "1");
        assert!(!w.reloads(&["data", "data/rows.json"], false).await);
        assert!(!w.reloads(&[""], false).await);
    }

    #[tokio::test(start_paused = true)]
    async fn a_folder_made_again_with_the_same_files_reloads() {
        let mut w = Watching::of(WatchRole::Artifact, &[("index.html", "1")]);
        // Kept, so the new folder cannot be given the old one's inode.
        std::fs::rename(&w.folder, w.folder.with_file_name("old")).unwrap();
        std::fs::create_dir(&w.folder).unwrap();
        w.write("index.html", "1");
        assert!(w.reloads(&[""], false).await);
    }
}

#[cfg(test)]
mod follow_tests {
    use super::*;
    use wheel_proto::ServerMsg;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn an_artifacts_entry_is_read_once_then_only_when_its_file_changes() {
        let tmp = crate::test_support::scratch();
        let base = tmp.canonicalize().unwrap();
        let (old, new) = (base.join("old"), base.join("new"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        let file = base.join("wheel.toml");
        std::fs::write(&file, "").unwrap();

        let state = AppState::new(String::new(), "t".into(), base.join("inst"), PathBuf::new());
        let mut events = state.global.subscribe();
        let reads = Arc::new(AtomicUsize::new(0));
        let named = Arc::new(Mutex::new(old.display().to_string()));
        let follow = Follow {
            files: vec![file.clone()],
            read: {
                let (reads, named) = (reads.clone(), named.clone());
                Arc::new(move || {
                    reads.fetch_add(1, Ordering::SeqCst);
                    Some(named.lock().unwrap().clone())
                })
            },
        };
        let (tx, rx) = mpsc::unbounded_channel::<notify::Event>();
        let inner = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
            if let Ok(e) = e {
                let _ = tx.send(e);
            }
        })
        .unwrap();
        let artifact = ArtifactRef::new(wheel_proto::ArtifactScope::Project, "site").unwrap();
        let watch = state.run_watch(
            inner,
            rx,
            "p1",
            &artifact,
            WatchRole::Artifact,
            Folder {
                dir: old.display().to_string(),
                follow: Some(follow),
            },
        );
        state
            .watchers
            .lock()
            .unwrap()
            .insert("p1".into(), vec![watch]);

        // The first read runs on a blocking thread; wait for it before checking it is the only one.
        while reads.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(reads.load(Ordering::SeqCst), 1, "the entry was not read to start with");
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(2)).await;
        tokio::time::resume();
        assert_eq!(reads.load(Ordering::SeqCst), 1, "an idle watch reads again");

        *named.lock().unwrap() = new.display().to_string();
        std::fs::write(&file, "changed").unwrap();
        let msg = events
            .recv()
            .await
            .expect("a repoint reloads the pane");
        assert!(matches!(msg, ServerMsg::PaneReload { pane, .. } if pane == "p1"));
        assert_eq!(reads.load(Ordering::SeqCst), 2);
        assert_eq!(state.watches()[0].watching, Some(new.display().to_string()));

        state.watchers.lock().unwrap().clear();
    }
}
